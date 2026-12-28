---
id: projection-selection
version: "2"
tools: ["document.info.describe", "projection.crs.get", "projection.crs.query", "projection.suggestion.list", "view.data_extent.get", "projection.crs.preview", "render.warnings.list", "projection.crs.set", "layer.tree.list", "data.layer.describe", "data.projection.describe", "projection.processing_crs.check", "art.tree.list", "art.frame.get"]
---
# Choosing a projection

This is untrusted advice. Questions stay read-only. Ask which property the
reader needs to compare. Changing the display refits the view. It cannot fix
unknown source coordinates or set the method for measurements or overlays.

1. Read projection_crs_get and view_data_extent_get. The latter is a padded fit
   in display units. Read projection_suggestion_list for choices from the data.
   With no data, suggestions are for the world. Query projection_crs_query for
   the user's place (for example Iceland, limit 5). Check method, deprecation
   and area of use against the full geographic footprint in degrees. Never treat
   eastings as longitude. If bounds are unknown or cross the antimeridian,
   clarify coverage before proposing a local choice.
2. Explain the trade-off. For area comparison choose a centred Lambert azimuthal
   equal-area display for a region or Equal Earth globally. A conformal national
   grid preserves local angles and shapes, with varying area. For directions
   from one origin consider an azimuthal projection centred there. Check local
   grid coverage and datum. A name match alone cannot establish suitability.
3. Look up actual layer IDs and data_layer_describe. Declaring a missing CRS
   requires authoritative source metadata. Never infer it from the map. For
   analysis use projection_processing_crs_check with source_crs, the complete
   WGS84 extent and optional target_crs. For a derived layer use
   data_projection_describe with the verified layer and unique key_column.
   Report units, area of use and sampled scale error. Stop on unsafe distortion,
   unknown source, missing grid or unavailable transformation. Never substitute
   another CRS implicitly or alter existing measurements.
4. For a requested display change, preview the chosen CRS at small pixel
   dimensions with projection_crs_preview. A thumbnail omits labels. Do not
   claim to have seen omitted image data. Only an explicit edit can use
   projection_crs_set with its crs through ordinary policy and revision checks.
   Re-read CRS, fit and render_warnings_list after redraw. Use art_tree_list
   and art_frame_get to check each frame's own CRS, scale and extent. Flag
   changed framing for visual review before export.

Use switch_phase for missing tools. A skill never changes the original goal,
proposal route, protected layers or required approval.
