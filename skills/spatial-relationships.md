---
id: spatial-relationships
version: "1"
tools: ["host.selection.get", "layer.tree.list", "data.layer.describe", "data.projection.describe", "data.derived.describe", "data.derived.preview", "data.derived.apply"]
---
# Match whole features across layers

Read host_selection_get, layer_tree_list and data_layer_describe for both
layers. Confirm geometry, stable unique non-null keys, active primary and
the entire second layer. Ask which boundary treatment and output to use
when ambiguous. For cut geometry use overlay. A distance corridor requires
a buffer. Check the projected CRS and units via data_projection_describe.

In by_location the primary is the first operand. For points in polygons,
within excludes edge-only contact and covered_by includes edges. Reverse
these as contains or covers. Intersects includes any contact. Touches
excludes interior intersection. Explain overlaps, crosses or equals before
using them. Choose output.mode explicitly.

- extract keeps one row per matching primary with every matching right key.
- one_to_many adds a row and prefixed fields per pair. Count duplicates.
- summary adds bc_match_count and named aggregates, for example
  {"function":"sum","field":"value","output":"zone_sum"}. State how many
  nulls were excluded. An unmatched row has count zero and a null sum.

For the last two set keep_unmatched explicitly, normally true. Choose a
noncolliding prefix for pair and nearest joins. For distance alone use
nearest. For attributes use nearest_join with method "planar", unit
"metres", "feet" or "us_survey_feet", prefix and keep_unmatched. Verify
projection suitability for both layers and at most 256 primary rows.
Maximum is inclusive, including zero. Omit it for unlimited distance.
Exact ties retain all right keys. The first in text order supplies fields.

Use switch_phase to document_data with the missing dotted ID as reason.
Call data_derived_describe then data_derived_preview with identical source,
key_column, name, optional keys and process. Include processing_epsg and
operation.kind plus other.layer and other.key_column. For by_location set
predicate and output. Report pairs, multiplicity, selected_keys, ties,
prefix, unmatched rows and warnings. Row IDs expire with the revision.
Review the fresh native estimate and preview in Geoprocessing. The person
can select matches or add a separate layer. Recheck both inputs after edits.
