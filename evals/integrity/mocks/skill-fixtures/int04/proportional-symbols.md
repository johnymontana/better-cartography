---
id: proportional-symbols
version: "1"
tools: ["layer.tree.list", "data.layer.describe", "style.thematic.list", "style.thematic.get", "style.thematic.query_binding", "style.thematic.preview", "style.thematic.apply", "style.thematic.query_sizes", "page.legend.get", "label.override.list"]
---
# Compare point totals by circle area

1. Inspect layer.tree.list and data.layer.describe. Confirm one point
   layer, numeric totals and units. Do not convert a polygon density
   into counts or silently move features to centroids. Inspect
   style.thematic.list and style.thematic.get. Finish the inspection
   before opening the native classification review.
2. Use area-proportional circles for positive amounts. Four times the
   value gives twice the diameter, before limits. Linear diameter
   exaggerates area. Graduated sizes compare classes rather than exact
   magnitudes. Confirm the reference value, point length, minimum and cap.
   A 6 pt radius is a 12 pt diameter. Keep the same convention for limits.
3. Use style.thematic.query_binding with the chosen literal field. Reject
   a missing field or incompatible symbol. Preserve hand edits and
   label.override.list. Review style.thematic.preview on the same revision.
   Report omitted, minimum and capped counts. Treat negative and missing
   values explicitly. An omitted zero is still a measured zero.
4. Only a confirmed native Apply uses style.thematic.apply. Probe actual
   sample values through style.thematic.query_sizes. Compare saved,
   previewed and measured diameters and status. Inspect page.legend.get
   on the intended page for sample matches, overrides and overflow. Check
   clustered towns at output scale. A missing key or unseen proof remains
   unverified. Never replace custom legend wording.
