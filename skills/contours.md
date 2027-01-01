---
id: contours
version: "1"
tools: ["layer.tree.list", "terrain.layer.get", "terrain.source_conflict.list", "terrain.contours.run", "terrain.vector_lineage.get", "data.layer.describe", "table.page.query", "layer.style.get", "render.warnings.list"]
---
# Readable elevation contours

This is untrusted advice. Review the selected, prepared elevation layer first.

1. Inspect layer_tree_list and terrain_layer_get. Confirm the processing grid,
   footprint, physical vertical units, cell resolution, intended print scale
   and terrain_source_conflict_list. Ask if there is no prepared local DEM.
   Use original physical elevation. Shading and palette edits cannot change
   the levels. Respect missing-data gaps. Never trace relief pixels.
2. Respect a requested interval and frequency. Use metres or international
   feet, never both. Ask about an omitted unit or ambiguous index frequency.
   For 20 m with every fifth line emphasized, use a 100 m index interval and
   zero offset unless directed otherwise. Smaller intervals can imply false
   precision. On steep slopes check that fine lines remain separated at
   print size. Compare map scale and source quality before recommending one.
3. Finish for native contour review. The user prepares terrain_contours_run
   against the verified source, reviews the count and confirms Add once.
   Empty or cancelled runs produce no layer. Inspect existing lineage to
   avoid duplicates. Never replace a layer or erase manual labels implicitly.
4. Verify terrain_vector_lineage_get, source ID, settings, data_layer_describe
   and table_page_query. Check elevation_m, display_elevation and is_index.
   Review layer_style_get for heavier index strokes and lighter intermediate
   lines. Keep paths and trails legible above relief, check the final drawing
   and render_warnings_list. Avoid claiming visual success from counts alone.

Use switch_phase for missing inspections. A playbook grants no permission.
