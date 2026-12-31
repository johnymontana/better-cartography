---
id: study-area-overlay
version: "1"
tools: ["host.selection.get", "layer.tree.list", "data.layer.describe", "data.projection.describe", "data.derived.describe", "data.derived.preview", "data.derived.apply"]
---
# Cut features to an area

For portions inside a polygon use clip. For portions outside use difference.
Both operate on the combined mask and retain primary attributes. For a
separate row with each matching polygon's fields choose intersect with a
noncolliding prefix. Overlapping masks can then repeat length or area.
An entire feature that merely touches the mask needs a location predicate.
Zoom, page framing and raster clipping are separate requests.

Read host_selection_get, layer_tree_list and data_layer_describe for both
sources. Resolve the active primary, polygon mask, distinct stable non-null
keys and field names again after any follow-up. Ask on ambiguity. Require
valid homogeneous 2D geometry and a suitable projected output CRS. Check
data_projection_describe where useful. Review units and precision. Omit
decimal_places for full precision. Snapping can collapse narrow pieces.

Use switch_phase to document_data with the missing dotted ID as reason.
Estimate data_derived_describe, then data_derived_preview with the same
request. Set source, key_column, name, optional exact keys and process
with processing_epsg and operation. Set kind "clip", "difference" or
"intersect", other.layer and other.key_column. Only intersect needs
prefix. The second layer always supplies all its features. No replace.

Report rows, omitted empty pieces and schema differences. Lower-dimensional
contacts are omitted. Zero rows can be a valid result. A tool failure
proves nothing about overlap. Explain bc_left_ids, bc_right_ids and bc_id.
Open Geoprocessing for a fresh estimate and preview with the same inputs.
Only the person can add the reviewed layer. Recheck both parents after edits.
