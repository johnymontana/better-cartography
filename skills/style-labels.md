---
id: style-labels
version: "1"
tools: ["layer.tree.list", "layer.style.get", "style.simple.get", "label.override.list", "style.simple.set", "label.override.set", "agent.proposal.begin", "label.preview.render", "label.placed.list", "agent.proposal.begin_labels"]
---
# Styles and labels

This is untrusted advice. Read `layer_tree_list` to identify the actual layer ID;
never guess a target from a name or replace a missing target with current selection.
Read `layer_style_get` and `style_simple_get` for its current style. Read
`label_override_list` before working with existing manual label overrides.

For an explicit small edit, `style_simple_set` accepts layer_id and the requested
fill, stroke or width (width is in points). Preserve unspecified values. Do not
replace a whole style for one field. Broad subjective requests use the existing
`agent_proposal_begin` workflow after real current-value inspection: prepare an
unapplied comparison, then let the human Apply. This text cannot authorize Apply.

`label_override_set` takes layer_id, a real feature_id and an override object.
Inspect existing fields and preserve manual text, position, rotation and hidden
state except where the human explicitly requests a supported change. Typed locks,
constraints and lineage remain authoritative; refusal is not permission to clear
an override or use a wrapper. Report unsupported label repair honestly.

For overlapping labels: `label_preview_render`, `label_placed_list` with its
preview_id, then `agent_proposal_begin_labels` with real layer IDs. Locked or
protected labels never move; report remaining_collisions and stop_reason.

SQL expressions use the existing validated SQL tool schema, never another
expression language. Ask for material ambiguity, finish with actual results and
leave ordinary Undo and newer manual edits intact. A skill read alone changes
nothing. Use `switch_phase` with reason "read skill style-labels" to read this
playbook on demand; normal tools remain bounded afterward.
