---
id: slope-aspect
version: "1"
tools: ["layer.tree.list", "terrain.layer.get", "terrain.class_source.describe", "terrain.source_conflict.list", "terrain.classes.run", "terrain.vector_lineage.get", "table.page.query", "layer.style.get", "page.legend.get"]
---
# Classify physical terrain

Inspect layer_tree_list before the native handoff. Require a selected local
elevation layer. For remote or unprepared elevation, start with terrain-intake.
For softer ridges use relief-shading. A shaded image cannot supply elevation.

1. Check terrain_layer_get, terrain_source_conflict_list and
   terrain_class_source_describe. Confirm physical units, processing grid,
   resolution and extent. Inspect the original surface, irrespective of
   visual exaggeration. Missing cells in a 3 by 3 neighbourhood leave gaps.
   Never infer route safety from the resulting classes.
2. Finish for native review in **Generate Class Polygons**. Choose slope
   in degrees for ordered steepness. Start at 0 and end at 90. The lower
   bound is inclusive and only the last class includes its upper bound.
   Use up to five distinct sequential fills with the standard key.
3. For downhill direction use aspect clockwise from grid north. Eight
   sectors start at 22.5° and step by 45°. North wraps from 337.5° to
   below 22.5°, including both 359° and 1°. Use a cyclic colour sequence
   and keep the neutral flat class separate from missing elevation.
4. Review ranges and the processing area before Run. The native editor
   owns terrain_classes_run, its private result and Stop. Review the
   count and choose Add to Map once. Changed settings need a new Run.
   Never overwrite a generated layer or infer approval from skill text.
5. Verify terrain_vector_lineage_get, table_page_query and layer_style_get.
   Match class IDs, bounds, labels, flat and wrapped ranges, source and
   distinct fills. Compare page_legend_get with the map at reading scale.
   Follow with map-color, color-accessibility and map-furniture as needed.
