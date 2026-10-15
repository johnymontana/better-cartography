# #45 Interactive Agent Preview tool scope

The owner narrowed M3 to **Interactive Agent Preview** on 2026-10-14; full-agent
coverage remains M3.1. The host selects the immutable
`AgentCapabilityScope.interactivePreview` from the shared CartoAgent package.
Chat and the shared runner use that same object. It is absent from model arguments,
transcripts and restored conversation facts, and it never grants mutation authority.
The actual Rust control, schema, policy, document identity and revision still apply.

The initial selection contains 36 read-only inspection rows and nine reversible
edit rows. Native File > Save and Edit > Undo remain ordinary document UI actions.
The model cannot undo a later manual edit or issue a native lifecycle/file action.

## Selected inspection rows

- `capability.engine.describe`, `capability.registry.list`, `capability.registry.describe`
- `document.identity.get`, `document.info.describe`, `document.project.get`,
  `document.revision.get`, `document.revision.check`, `document.history.get`,
  `document.changes.observe`
- `agent.context.get`, `agent.context.list`, `agent.constraint.list`
- `host.context.get`, `host.selection.get`
- `layer.tree.list`, `layer.tree.query`, `layer.blend.list`, `layer.style.get`
- `data.layer.describe`, `data.raster_layer.describe`, `projection.crs.get`
- `style.simple.get`, `style.raster.get`, `style.preset.list`, `style.ramp.list`,
  `style.swatch.list`, `style.symbol_default.get`, `style.sql_helper.list`
- `view.extent.get`, `view.scale.get`, `view.scale_hidden.list`, `view.data_extent.get`,
  `view.feature_extent.get`, `view.fitted_extent.get`, `view.feature.query`

## Selected mutation rows

- `layer.name.set`, `layer.opacity.set`, `layer.visibility.set`, `layer.blend.set`,
  `layer.scale_range.set`
- `style.simple.set`: constant fill/stroke colors and numeric stroke width only
- `view.extent.set`, `view.extent.set_to_data`, `view.extent.set_to_features`

Raster-style replacement is initially excluded because it accepts arbitrary custom
ramp-stop arrays. Full style replacement/patches, preset application, SQL execution,
label overrides, layer restructuring/unlocking/removal, data and terrain mutations,
jobs, render/export/download, constraints mutation, and model Undo/Redo are excluded.
`capability.registry.run` and all change-set wrappers are also excluded: an allowed
outer wrapper cannot dispatch an excluded inner operation.

Discovery filters whole excluded rows, including their evidence and bindings.
Retained rows preserve the actual Rust fields and unknown metadata. Describe must
also check its target ID. Every normal invocation and original authorized replay
must enforce the selected exact ID before reaching the actual per-run binding.
Trusted native context synchronization remains an explicit source-only operation,
using the originating control and its exact private request receipt.

An actual active engine constraint requires the preview mutation surface to refuse
and remain read-only until that constraint's enforcement is supported. This must be
an authoritative check under Session serialization with the controlled invocation,
not a separate UI context snapshot or a model promise to honor a region.

Retained active constraint records are also document-wide: a bounded existence
query reads the actual UUID-bound conversation store across all conversations,
including records older than the history picker's limit. Before minting a preview
run, the shared runner uses these facts only to select inspection rows from its
actual manifest. It does not parse constraint text, restore an engine constraint,
or grant authority. A new chat cannot bypass this conservative restriction.
An unreadable store fails preparation rather than assuming no constraints.
Full restoration remains #554 in M3.1.

## Integration and verification status

Source-only draft on accepted main
`25c0d7e8a14665f10e7f7b4fd5aa21913c6d556a`. A static manifest inventory confirms all
45 selected IDs exist and are implemented, and all nine selected mutations are
marked undoable/reversible by the actual registry. New pure tests are drafted for
whole-row filtering, retained evidence, exact full-scope passthrough, malformed
metadata, omitted wrapper/deferred paths and the actual selected registry rows.
They have **not run** during the Data #579 build window.

Additional source-only regressions cover retained constraints after 1,002 newer
conversations and a store reopen, retirement of the recorded constraint, exact
document isolation, a closed-store failure, and manifest-derived inspection-only
selection. The chat's typed refusal explains retained constraints without exposing
internal issue/state codes. These updated checks are also unrun.

Additional native SDK/Engine/router tests are drafted for a constant stroke edit
whose real Agent-origin observer supplies dirty/Undo state, native Save/reopen,
an excluded registry wrapper with no effect, and an actual trusted-host constraint
that refuses edits while retaining inspection. An actual same-UUID package read
also retires a running presentation and its original native host. These tests do not add Chat-owned
Undo/dirty bookkeeping and are unrun until #637/#672/#504 are integrated.

#637 owns actual binding/dispatch/replay/describe enforcement and scope retention
across start/steer/model switch/recovery. The actual Rust active-constraint boundary,
#44/#579 control integration and #504 native chronological Undo/dirty events remain
required before production acceptance. Final fresh bindings, focused/full Swift
checks, exact merge CI and a running-app local-model receipt remain pending.
