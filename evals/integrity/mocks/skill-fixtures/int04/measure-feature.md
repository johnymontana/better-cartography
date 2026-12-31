---
id: measure-feature
version: "1"
tools: ["host.selection.get", "projection.measurement_policy.get", "projection.measurement.get", "layer.tree.list", "data.layer.describe", "data.projection.describe", "data.derived.describe", "data.derived.preview", "data.derived.apply"]
---
# Horizontal length and area

Read host_selection_get. For advice use a single selected_feature_ids pair
at this revision. Ask which feature if there are none or several. Ask for
the source CRS if missing and which foot definition if unspecified. Never
invent a geometry from a name, map scale or screen distance.

Read projection_measurement_policy_get. Use projection_measurement_get with
request.source containing type "feature", layer_id and feature_id from
that pair. Omit policy to use the saved one. Do not save a new policy.
Check the source, method, operation and warnings. Ellipsoidal distance
follows the ellipsoid. Planar distance uses the stated projected CRS and
its local distortion. Both are horizontal. Z is not slope distance.

Use length_m for length or perimeter and area_m2 for polygon area. Holes
reduce area and add perimeter. Divide by 1609.344 for international miles
or 1000 for kilometres. Square the factor for square units. A hectare is
10,000 m². One international foot is 0.3048 m and a US survey foot is
1200/3937 m. State units and method. Stop on missing or invalid evidence.

Only for requested saved fields, inspect layer_tree_list, data_layer_describe
and data_projection_describe. Confirm stable non-null unique keys, exact
scope and projected processing EPSG. Row IDs expire and are never keys.
Use switch_phase to document_data with the missing dotted ID as reason.
Estimate data_derived_describe, then use data_derived_preview with the same
request. Specify source, key_column, name, optional exact keys and process
with processing_epsg and operation kind "measure", method "ellipsoidal" or
"planar", unit "metres", "feet" or "us_survey_feet". Preview bc_length
and bc_area with squared units and parent keys. No replace. Review in
Geoprocessing, where the person estimates and previews the current inputs
again and chooses Add. Only that reviewed native transaction may apply.
