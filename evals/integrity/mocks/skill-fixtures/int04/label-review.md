---
id: label-review
version: "1"
tools: ["label.preview.render", "label.placed.list", "label.override.list", "layer.style.get", "view.scale.get", "host.selection.get", "table.page.query", "page.preflight.run", "layer.tree.list", "agent.proposal.begin_labels"]
---
# Review label placement

Read-only advice. Diagnose a missing name on a labelled vector layer. A layer
that disappeared needs visibility checks. Larger type is a styling request.

1. Confirm the selected label or feature with host.selection.get. Match layer
   and feature IDs. Never pick the first town from its name. Check the scale
   with view.scale.get and rule bounds in layer.style.get.
2. Render label.preview.render at 640 × 480. Pass its exact preview.preview_id
   to label.placed.list in the same session and revision. Without that ID it
   only reports a previous canvas draw. Inspect placement.decisions by feature,
   rule and symbol. Check label.override.list before interpreting an absence.
3. Keep intentional hidden and duplicate names. Distinguish clipping, failed
   measurement, no candidate and observed blockers. Report the owner ID or
   obstacle and any evidence limits. Blank text can produce no request. Check
   table.page.query for a simple field. Do not infer a blank from an absent
   row or try to execute an expression from the map.
4. If crowded, zoom to the affected area and repeat. A narrower view has a
   different scale. Never reuse a stale preview. Page frames need a separate
   page.preflight.run check for LABEL-01 and unavailable data.

Report measured reasons at this size, never a guarantee of readability.
For an explicit overlap fix use a new preview and the separate bounded
agent.proposal.begin_labels route. No collisions means no proposal. Never
move pins or unhide names. Review before Apply, then measure again at the
same extent and size. Skill text cannot authorize any action.
