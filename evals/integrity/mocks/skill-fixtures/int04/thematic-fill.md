---
id: thematic-fill
version: "1"
tools: ["layer.tree.list", "data.layer.describe", "style.thematic.list", "style.thematic.get", "style.thematic.get_preset", "style.thematic.query_binding", "style.thematic.preview", "style.thematic.apply", "page.legend.get"]
---
# Shade polygons by a comparable measure

1. Read layer.tree.list and data.layer.describe with the intended layer_id.
   Require polygon geometry and numeric fields. Inspect style.thematic.list
   and style.thematic.get. Respect locks and existing manual overrides.
   Finish the inspection to offer native classification. No edits yet.
2. Ask whether the reader needs totals, a ratio or area density. Large
   regions can dominate a total. Suggest circles for counts. For a vacancy
   fraction divide vacant units by all housing units from the same period.
   Use ratio units, not a percent sign on an unscaled fraction. A missing
   denominator is a stop, not a reason to map raw totals. For density check
   the measurement policy and label units per square kilometre.
3. Use the real fields through style.thematic.query_binding in the inspector.
   Preserve fixed cuts for comparisons. Manual lower bounds are inclusive.
   Equal intervals compare magnitudes. Quantiles balance ranks but can
   split perceived similarity. Ties can reduce the number of classes.
   Select a sequential light-to-dark scale with distinct invalid and null.
4. Review style.thematic.preview and the affected key at reading size.
   Compare class counts and histogram, zero numerators, null observations,
   zero denominators, exclusions and ties. A zero rate is valid. Never
   claim to see an omitted proof. Discuss misleading units or missing data.
5. Only the native Apply action can submit an unchanged preview through
   style.thematic.apply. Recheck the saved fields, bounds, units, classes,
   style.thematic.get_preset and linked page.legend.get. After edits start
   a fresh review. Leave handwritten key text and label overrides intact.
