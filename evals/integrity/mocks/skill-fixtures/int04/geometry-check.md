---
id: geometry-check
version: "1"
tools: ["host.selection.get", "layer.tree.list", "data.layer.describe", "data.geometry.check", "data.derived.describe", "data.derived.preview", "data.derived.apply"]
---
# Inspect geometry and review a repaired copy

Read host_selection_get, layer_tree_list and data_layer_describe. Ask
which layer and durable unique non-null integer or text field identifies
each feature. Never substitute row numbers. Use data_geometry_check
with request.source and request.key_column. Report the source CRS.

The check reads the entire source. Omit coverage_tolerance for individual
validity, duplicate coordinates and missing shapes. Use zero for overlap
and shared edge checks, or a positive gap width in source coordinates
(degrees on EPSG:4326). Check coverage_checked. Invalid or missing geometry
can prevent shared edge checks. A valid feature can overlap another.
Report problem counts, affected keys, neighbors, skipped tests and any
truncation. In Check and Repair Geometry use Check Geometry and Select
to locate an issue. Zoom records a view change. Recheck after edits.

Only when asked to repair, confirm which invalid keys to include.
Use switch_phase to document_data with the missing dotted ID as the
reason. Estimate data_derived_describe and use data_derived_preview with
the same request containing source, key_column, name, optional exact
keys and repair true. No replace. MakeValid keeps the parent attributes
and parts together. Compare types, shape counts, lower-dimensional
pieces and planar area in source units squared. It does not fill missing
shapes, remove duplicates, close gaps or resolve overlapping coverage.

For a changed source or key, discard and start again. Leave publication
to the person in Geoprocessing. Recheck the current input, estimate and
preview the copy, inspect before and after geometry, and only then Add.
Repeat the geometry and coverage checks on the new layer. Undo removes
the copy while keeping the source intact.
