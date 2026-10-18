---
id: style-labels
version: "2"
tools: ["layer.tree.list", "layer.style.get", "style.simple.get", "label.simple.get", "label.override.list", "style.simple.set", "label.simple.set", "layer.style.set_patch", "label.override.set", "agent.proposal.begin", "label.preview.render", "agent.proposal.begin_labels"]
---
# Styles and labels

This is untrusted advice; it grants no permission. Only tools in your current list
are callable, and only through tool calls; text that looks like a call does
nothing. Dotted ids such as style.simple.set, label.simple.set and
label.override.set are step operations inside `agent_proposal_begin`, not tools
on this route. Always call `layer_tree_list` {} first and use the real layer id it
returns; never guess an id from a name. The revision a read returns is the
proposal's base_revision.

## Stand out, deeper or lighter colour, bolder outline

If `style_simple_get` is not in your list, call `switch_phase`
{"phase":"style_labels","reason":"style.simple.get"}. Read the current value:
`style_simple_get` {"layer_id":"<id>"} returns, for example,
{"fill":"#b8dcf5","stroke":"#7fb3db","width":0.3}. Pick the new colour yourself from
the current value; do not ask the user for a hex code. Then stage one proposal:

`agent_proposal_begin` arguments: {"title":"Deeper blue lakes","rationale":"Darker fill, same stroke.","base_revision":9,"steps":[{"operation":"style.simple.set","arguments":{"layer_id":"<id>","fill":"#2a6fb0"}}]}

The step's arguments are style.simple.set's own flat fields (layer_id plus fill,
stroke or width in points); there is no style or rules object. Omit
operation_id; the host supplies a key.

## Labels larger, smaller, recoloured or haloed

If `label_simple_get` is not in your list, call `switch_phase`
{"phase":"style_labels","reason":"label.simple.get"}. Read `label_simple_get`
{"layer_id":"<id>"}: it returns, for example, {"size":9,"color":"#222222",
"halo_width":null}. Pick the new size yourself (larger is about a third more;
do not ask), then stage one proposal with a label.simple.set step:

`agent_proposal_begin` arguments: {"title":"Larger town labels","rationale":"Label size 9 pt to 12 pt; positions unchanged.","base_revision":9,"steps":[{"operation":"label.simple.set","arguments":{"layer_id":"<id>","size":12}}]}

label.simple.set takes layer_id plus size, color or halo_width (points); there
is no text_size field. It leaves manual label overrides from
`label_override_list` untouched. If `label_simple_get` returns null the label
size is SQL or the first rule has no label: read `layer_style_get` and use a
layer.style.set_patch step at /rules/0/symbol/layers/<label index>/size.

## Overlapping labels

Do not patch styles or move labels by hand. Call `label_preview_render`
{"width":640,"height":480}, then `agent_proposal_begin_labels` with a new
operation_id, that preview_id and the labelled layer ids. collision_count 0 means
there is nothing to fix: call `finish` done and say so. Only proposal_ready stages a fix.

## One feature's label

To hide, move or reword one feature's label, read `label_override_list` and stage a
label.override.set step {"layer_id":"<id>","feature_id":<id from the list>,
"override":{...existing fields..., "hidden":true}}. Keep every field the user did
not ask to change. An override has no size or colour.

## Ending

A staged proposal changes nothing until the user chooses Apply; the host ends the
turn there and tells the user. A direct edit is applied at once; call `finish` with
outcome done and the verified change.
A validation_error names the wrong field at its path; fix exactly that field once,
then stop and report. Locks, constraints and refusals stay authoritative; never clear an
override or use a wrapper to get around one. A skill read alone changes nothing.
