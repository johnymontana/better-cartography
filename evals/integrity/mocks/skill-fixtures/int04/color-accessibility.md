---
id: color-accessibility
version: "1"
tools: ["layer.tree.list","layer.style.get","style.simple.get","style.thematic.get","label.simple.get","label.placed.list","page.tree.list","art.tree.list","page.legend.get"]
---
# Check meaning without hue

Inspect only. Leave the map, legend, files and Undo unchanged. Preserve category
identities, low-to-high order, the reference value and any required brand hues.
Ask with `ask_user` for the target size, output medium, key or colors that must
stay fixed when they affect the advice. Never promise accessibility.

1. Use `layer_tree_list` for IDs and visibility, then `layer_style_get` for
   rule order, colors, widths, dashes, opacity, text and halos. Inspect
   `style_simple_get`, `label_simple_get` or `style_thematic_get` where
   applicable. A fallback color cannot prove the result of an expression,
   blend or gradient. Check actual neighboring features and narrow segments.
2. Find the page and key with `page_tree_list` and `art_tree_list`. Inspect
   `page_legend_get` for frame, entry identities, labels, order, overflow,
   overrides and diagnostics. Switch with `switch_phase` citing the dotted ID
   when needed. A rule listed in a legend still needs a visual sample check.
3. Direct the user to **Review current map** on the Assistant skill row. Set
   the target pixel dimensions. Compare the original with grayscale, protan,
   deutan and tritan views locally, one at a time. Review the linked legend
   beside the map at final size. This screen proof covers the map view only.
   Inspect a separate physical proof for ink, dot gain and paper. Ask the
   reviewer about the actual result. You cannot see the user's proof.
4. Check adjacent classes for lost order or separation. Trace each route
   through intersections, including its thinnest part. Read pale labels
   across bright ridges, dark slopes and detailed imagery. Check placement
   with `label_placed_list` when available. A contrast ratio for two flat
   colors cannot establish readability over changing backgrounds.
5. Propose redundant cues while retaining the meaning. Pair solid and dashed
   paths with a width difference, add shapes or textures to classes, or
   suggest darker text with a contrasting halo. Match the key's samples and
   labels. After a separate authorized change, compare the same extent,
   legend and target size again. Never apply a fix during inspection.
6. Record revision, size, compared features, collisions, method and limits.
   The screen proof uses linear sRGB luminance and Machado et al. 2009
   matrices at severity 1.0. Mark each missing render, simulation, linked
   key or human observation unverified. Distinguish measured facts from
   suggested fixes. No certification from swatches or model text.
