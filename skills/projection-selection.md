---
name: projection-selection
description: Choose a map projection from the extent, the latitude band and the map's purpose.
triggers: [projection, CRS, distortion, "which projection", reproject]
---

# Choosing a projection

1. Find the extent with `describe_layer` or `get_warnings`. Note the width in
   degrees of longitude and the centre latitude. When you have `suggest_crs`,
   start from its list (it applies the rules below to the data's extent).
2. Pick by extent and purpose:
   - **World**: Equal Earth (`EPSG:8857`) for thematic maps; Robinson for
     general reference; Winkel Tripel for a classic atlas look. Never Web
     Mercator for a printed world map.
   - **Continent / large country**: Lambert Azimuthal Equal-Area centred on
     the extent (`+proj=laea +lat_0=<lat> +lon_0=<lon>`), or Albers Equal-Area
     Conic with standard parallels at 1/6 and 5/6 of the latitude range for
     mid-latitude east–west extents.
   - **Country / region**: use the national grid if one exists (e.g. Swiss
     LV95 `EPSG:2056`, British National Grid `EPSG:27700`, NAD83 state plane
     or UTM zone for the US).
   - **City / local**: the UTM zone of the centre, or the local grid.
   - **Polar**: polar stereographic (`EPSG:3995` north, `EPSG:3031` south).
3. Call `set_projection` and then `render_preview`; check that the graticule
   curves gently and that shapes near the edges are not visibly sheared.
4. Mention the projection name in the layout's attribution block.

Avoid: Web Mercator above 60° latitude or for area comparisons; Plate Carrée
for anything printed.
