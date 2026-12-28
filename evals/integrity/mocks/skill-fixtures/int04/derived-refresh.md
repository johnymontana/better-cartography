---
id: derived-refresh
version: "1"
tools: ["data.derived.list", "layer.tree.list", "data.derived.preview", "data.derived.apply"]
---
# Check and update saved results

Use data_derived_list to compare saved parent snapshots with the local
sources. Identify the changed inputs by layer_tree_list. A missing input
is unverified. Explain what to restore and keep the previous result.
If several results are stale, ask which one to review first.

Preview exactly the saved request with data_derived_preview. Retain
the destination ID, operation, parameters, selected keys and key columns.
Show the changed inputs, row additions, removals and changes, field
compatibility, affected labels, overrides, warnings and conflicts.
Stop on a lock, protected destination, conflicting edits or ambiguous
lineage. Suggest a separate layer for review without creating one.

Only an explicit choice to replace the result authorizes a single
data_derived_apply with that complete report. Recheck the revision and
parents first. Afterward verify the report, stable layer ID, recipe,
rows and source snapshots. Explain Undo. A declined review preserves
the existing result.

A provider update requires separate catalog.refresh.preview and network
permission. Do not contact a provider or acquire anything during this check.
