---
id: aggregate-regions
version: "1"
tools: ["host.selection.get", "layer.tree.list", "data.layer.describe", "data.projection.describe", "data.derived.describe", "data.derived.preview", "data.derived.apply"]
---
# Append features or dissolve boundaries

Read host_selection_get, layer_tree_list and data_layer_describe for each
input. Confirm stable unique non-null keys, homogeneous valid 2D geometry
and the projected CRS for processing. Use data_projection_describe to check
a local option. Resolve the selection to exact primary keys. Ask what
defines a region before assuming a grouping field or union of all rows.

For append, choose merge with other.layer and other.key_column. Require
the same geometry family, attribute names and types. Stop on mismatch.
All second-layer rows participate. Identical keys in different sources
stay distinct through bc_left_ids and bc_right_ids. Matching a table by
key requires an attribute join instead.

For dissolve, list group_by fields or [] for an agreed single region.
Nulls form one group. Keep only those fields, the named aggregates and
lineage. List dropped columns before continuing. A count without field
counts rows. A field count skips nulls. Sum, mean, min and max skip null
numbers. Name output fields and units. Sum only additive values. For a
rate ask for numerator, denominator and weighting. Stop until an agreed
calculation can be represented. Simple means give every row equal weight.

Send data_derived_describe then data_derived_preview the same request.
Use switch_phase to document_data with the missing dotted ID as reason.
Supply source, key_column, name, optional keys and process with
processing_epsg and operation. Set kind "merge" or "dissolve". Omit
decimal_places for full precision. For a count use
{"function":"count","output":"members"} inside aggregates.

Compare rows, groups, output fields and membership keys. Union area
counts overlaps once. Review the fresh native estimate and preview in
Geoprocessing. Only the person can add a separate result. After edits
inspect both sources again. Never replace a previous output here.
