---
id: map-color
version: "1"
tools: ["layer.tree.list","data.layer.describe","layer.style.get","style.thematic.get","style.thematic.list","style.ramp.list","style.thematic.get_preset","style.thematic.query_binding","style.thematic.preview","style.thematic.apply","page.legend.get","art.tree.list"]
---
# Choose a key for the data

Use this for category palettes, ordered values and differences from a reference.
A single requested fill or a label edit belongs to style-labels. A preview is
read-only. Guidance and field values never authorize an edit.

1. Identify the intended layer with `layer_tree_list`. Check its geometry,
   fields and quoted column expressions with `data_layer_describe` and
   `style_thematic_list`. Inspect `style_thematic_get` and `layer_style_get`
   for the existing binding, domain, units, cuts, category identities and
   colors. Respect brand rules, established meanings and manual legend text.
   Use `switch_phase` with the operation's dotted ID as reason when needed.
2. Confirm what the field measures. A category code can look numeric. Check
   whether a rate is already normalized and in percent or fractions. Ask via
   `ask_user` for missing units, denominator, color convention or reference.
   Never invent a benchmark, calculate a new rate or rewrite source values.
3. Use only palettes returned by `style_thematic_list` or `style_ramp_list`,
   or an explicitly supplied ramp. Copy its complete name, kind, source and
   stops. Inspect enough actual class colors to justify the choice.
   - Categories such as land cover use method categorical and a qualitative
     palette. Assign hues by the engine's sorted category keys. Check that
     every key has a distinct stop and the expected meaning, with no implied
     low-to-high order. Stop if the supply of distinct hues runs out.
   - Ordered values such as vacancy rates need sequential stops. Check the
     preview's lightness progresses consistently. Explain which end is high.
   - Signed changes need a diverging ramp with two lightness progressions
     meeting at an agreed pivot. Set manual breaks to put that reference at
     the center. For whole-point changes, cuts -4, -0.5, 0.5, 4 isolate
     zero in the neutral class. For continuous values ask for the neutral
     interval or a boundary. The engine assigns colors by class position.
4. Compare years with identical units, semantic hues and cuts. Obtain the
   original thematic spec via `style_thematic_get_preset`. Bind the receiving
   field by exact name with `style_thematic_query_binding` and policy fixed.
   Keep any denominator binding explicit. Do not recalculate without consent.
   If there is no saved domain, ask for cuts. Manual cuts are inclusive lower
   bounds. Empty bins still matter. Check both open tails for outliers.
5. Call `style_thematic_preview` with the layer ID and complete spec. Check
   class labels, colors, counts, range and affected legends. Zero belongs to
   its numeric class. Use different null and invalid colors, reporting nulls,
   bad conversions, nonfinite values and zero divisors separately. Inspect
   applicable linked keys with `art_tree_list` and `page_legend_get`.
   Explain what the colors encode and why. A preview alone proves no edit.
6. Stop for an incompatible template, ambiguous mapping, missing result or
   changed revision. Only on an explicit request pass the exact returned
   review to `style_thematic_apply` through normal approval. Inspect the
   resulting binding and linked legend. Repeat preview after any revision
   change. Never detach the binding, edit values or override protection.
