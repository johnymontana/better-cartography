---
id: map-comparison
version: "1"
tools: ["layer.tree.list","host.context.get","data.layer.describe","table.page.query","style.thematic.get_preset","style.thematic.query_binding","style.thematic.preview","art.tree.list","art.frame.get","art.frame_override.list","page.legend.get","style.thematic.apply"]
---
# Compare two district maps over time

Use this when a reader needs to distinguish actual differences from a
change in classification. A single palette request belongs to map-color.

1. Identify both classified polygon layers with `layer_tree_list`. With
   more than two, confirm a current two-layer selection using `host_context_get`.
   Inspect both schemas with `data_layer_describe` and both saved bindings
   with `style_thematic_get_preset`. Use thematic-fill first for missing
   classifications. Keep rates and totals separate. A percent and a
   fraction differ by a factor of 100.
2. Check complete tables with `table_page_query`. This check covers up to
   1,000 districts per layer. Match unique district_id or GEOID values
   exactly, including leading zeros. Require a single year, vintage or
   observation_year in each table. Equal IDs cannot prove unchanged
   geography. Check both boundary versions, populations at risk, dates,
   denominator definitions, methods and coverage against source records.
   Use source-compatibility and, for estimates, estimate-reliability. Stop
   for uncertainty about comparability. Never infer geometry from a name.
3. Compare levels first. A rise from 10% to 15% is five percentage points
   or 50% relative to the earlier level. Relative change from zero is
   undefined. A class can hide a change within its interval. Two dates
   alone cannot establish a lasting trend or statistical significance.
4. Use `style_thematic_query_binding` with policy fixed, the earlier saved
   spec and exact later field and denominator. Never fit separate natural
   breaks. Use `style_thematic_preview` on both saved keys and the later
   layer with the shared key. Preserve cuts, open tails, colors, units and
   empty classes. Check nulls, invalid conversions, nonfinite values and
   zero denominators separately. Zero is a measured value. A district at
   10% enters the class starting at 10% and falls below a 12% cut. Flag any resulting
   color difference even though its value is unchanged.
5. Locate two visible frames and linked legends using `art_tree_list`,
   `art_frame_get`, `art_frame_override_list` and `page_legend_get`. Check one
   period per frame, equal projection, scale, extent and orientation.
   Check all labels, empty bins, missing and invalid swatches and overflow.
   Distinguish a proposed key from the existing page. Inspect both proofs
   at final size and ask a reader to locate an unchanged district.
6. Source confirmation is separate from permission to edit. Only after
   explicit review send the exact later-layer preview to `style_thematic_apply`.
   Decline preserves both styles. After any revision repeat both previews,
   check affected keys with legend-review, then use map-description to
   explain the result and its limits. Never rewrite source data.
