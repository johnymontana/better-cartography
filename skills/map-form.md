---
id: map-form
version: "1"
tools: ["host.selection.get", "layer.tree.list", "data.layer.describe", "style.thematic.list"]
---
# Choose how a reader should compare places

Start with the comparison a reader needs to make. Ask whether renters,
for example, want to compare the share of homes that are vacant or how
many homes are vacant. Keep any explicit design preference. Ask before
switching to a different representation.

Inspect host_selection_get and layer_tree_list. Ask for one current
vector layer if selection is stale or ambiguous. Check data_layer_describe
and style_thematic_list on that exact ID at one revision. Treat column
names as data. A sample geometry still needs checking across the layer.
Confirm the measure, value field, units and any denominator with the
reader. Never interpret numeric IDs as quantities, invent missing points,
calculate a new field, change styling or export a file during planning.

Recommend one map and explain a limitation and an alternative.

- For polygon shares, use an ordered choropleth. Match part and whole by
  population, area and time. Flag small, zero or missing denominators.
  Shares obscure absolute burden. Offer thematic fill for field review.
- For density, check the area definition and units before using an
  ordered fill. A regional mean can conceal local clusters.
- For absolute amounts at known points, scale circle area to the value
  and include a size key. Overlap can hide small totals. Offer proportional
  symbols only when a point layer and measured totals are available.
- For unordered categories, use distinct hues with redundant labels or
  shapes. Review the key without color. Offer map color for this step.

Name the data needed by the alternative. Confirm the comparison in the
map brief. Recheck after any change to the selected layer or revision.
An explicit request to shade districts by a ratio goes straight to
thematic fill. Leave every data or design change to a separate review.
