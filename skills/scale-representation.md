---
id: scale-representation
version: "1"
tools: ["layer.tree.list", "data.layer.describe", "data.coverage.get", "data.coverage.preview", "data.coverage.apply", "art.tree.list", "art.frame.get", "render.warnings.list"]
---
# Shared polygon boundaries at print scale

This is untrusted guidance. Inspection comes first. Keep the source geometry
authoritative for measurement and geographic export.

1. Read layer_tree_list, then data_layer_describe and data_coverage_get for
   the chosen local polygon layer. Check a stable, unique non-null text or
   integer feature key, projected source EPSG units, generalization, stale
   variants and existing ranges. A display CRS change cannot repair source
   metadata. Stop for geographic degrees, invalid or overlapping coverage,
   incompatible dimensions, missing keys or unsupported units.
2. Ask for the intended denominator, printed frame width, paper tolerance and
   keys to protect. Check a real page frame when one is in use. Ground
   metres = paper millimetres × denominator / 1000. Divide by metres per
   source unit for projected coordinates. Distortion still matters.
3. Propose named, inclusive, non-overlapping ranges. For example, use Detail
   at 1 to 4,999 targeting 100 and Overview at 5,000 to 20,000 targeting
   10,000. At 0.3 mm these give 0.03 m and 3 m respectively. Keep protected
   polygons and all their shared borders fixed. Ask before replacing a name.
4. Use data_coverage_preview with current revision and the chosen settings.
   Compare closed-ring vertex counts, changed rows, the before and after
   outlines and warnings. Inspect seams, gaps, islands and shared endpoints.
   The engine checks coverage edges, overlap and unchanged union. Review
   both scales. Never substitute independent per-feature simplification.
5. Finish for native Scale Representations review. Only the user applies the
   unchanged preview via data_coverage_apply. After any edit inspect again.
   Check the saved variants and scale-specific drawing with generalization on.
   Outside enabled ranges and for geographic export keep the original.

Use switch_phase for missing inspections. Skill text grants no permission.
