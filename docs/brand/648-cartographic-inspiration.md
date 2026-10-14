# Cartographic inspiration — second round

Prepared 2026-10-14 for #648 and draft PR #658. No direction is approved.
This is a curated design shortlist, not an objective ranking of the world's best maps.
Source descriptions below are grounded in the linked institutions/creators; the proposed
brand applications and assessments are our design judgments.

## References worth studying

| Reference | Why study it | Translation to Better Cartography |
|---|---|---|
| [swisstopo National Map 1:25,000](https://www.swisstopo.admin.ch/en/national-map-1-25000) and [map-reading guide](https://www.swisstopo.admin.ch/dam/en/sd-web/hsksjP-ltSHM/Kartenlesen-EN.pdf) | A detailed national mapping system combining terrain, transport, vegetation, water and labels. The guide identifies Frutiger lettering for legibility. | Let map detail coexist with a quiet page hierarchy; distinguish functional colors from decorative brand accents. Borrow disciplined hierarchy, not the institutional logo or proprietary font. |
| [Eduard Imhof's Walensee, 1938](https://ikgrelief.ethz.ch/examples/walensee/) | The 1:10,000 painted landscape makes terrain legible through artistic interpretation and dimensionality. ETH documents a 480 × 200 cm original. | Make landform a central visual subject; allow nuanced atmospheric color. Use original app-rendered relief eventually, not a fabricated screenshot or a copy of the painting. |
| [USGS historical topographic collection](https://www.usgs.gov/publications/standard-us-geological-survey-historical-topographic-map-collection), [topoView](https://ngmdb.usgs.gov/topoview/), [topographic mapping booklet](https://pubs.usgs.gov/gip/topomapping/topo.html) | Historical sheets offer a systematic vocabulary of contours, feature colors, names and marginal information. The booklet explains separate printing colors. | Warm paper, restrained rust contour linework, blue hydrography and compact technical labeling; avoid artificial distress or a retro-only identity. |
| [NPS Harpers Ferry Center publications](https://www.nps.gov/subjects/hfc/publications.htm) | Unigrid brochures share a layout system while accommodating maps, illustration and text; maps focus on visitor needs. | Strong title hierarchy, consistent spacing and action-focused navigation; original identity rather than NPS insignia or a copied brochure. |
| [Tom Patterson's cross-blended hypsometric tints](https://www.shadedrelief.com/hypso/hypso.html) and [maps/data](https://shadedrelief.com/maps-and-data.html) | Patterson describes combining elevation tints with environmental color, rather than assigning one universal color solely by height. | A natural-color map showcase with sage, sand and water hues; keep UI controls and error/success states outside the terrain palette. |
| [Heinrich Berann's panorama archive](https://www.berann.com/panorama/archive/) and [park panorama overview](https://www.shadedrelief.com/berann-panoramas/) | The documented park panoramas include North Cascades, Yosemite, Yellowstone and Denali. Perspective gives a broad, understandable view of terrain. | Atmospheric depth and an expansive hero composition; label illustration as illustration and avoid implying a shipped 3D panorama feature. |

Research access note: some Shaded Relief and USGS full-page requests returned 403;
their indexed descriptions were available. Do not treat that as a full visual inspection
of every original map. Source artwork is linked, not reproduced in this repository.

## Five additional directions

Each SVG is a complete brand/hero composition with a mark study, typography, palette,
sample copy and original vector art. The matching PNG is a reproducible review export.
Buttons are part of the picture; these are not implemented pages. Imaginary terrain is
decorative, not geographically valid contour data, a reference map or app output.

| Direction | Review board | Intended feel | Main tradeoff |
|---|---|---|---|
| **D — Alpine Atelier** | [SVG](concepts/round-2/d-alpine-atelier.svg) | Mineral blue, deep slate and restrained green; editorial serif headline with sans-serif UI; a simple summit mark. | Strong premium cartographic feel; the mountain mark needs more distinctive development and the brand must also represent non-terrain maps. |
| **E — Survey Edition** | [SVG](concepts/round-2/e-survey-edition.svg) | Warm sheet, rust contours, grid and survey-point mark; technical sans-serif typography. | Most explicitly topographic; avoid suggesting a government agency, surveying certification or an antique-only workflow. |
| **F — Park Modern** | [SVG](concepts/round-2/f-park-modern.svg) | Clear bold headings, dark editorial band, forest green and ochre; a constructed B study and readable route/land-use motifs. | Broadest practical website direction; keep sufficient distinction from institutional park identities. |
| **G — Living Atlas** | [SVG](concepts/round-2/g-living-atlas.svg) | Sea teal, sage and sand; serif/sans pairing; a layered-line mark and tinted landform composition. | Best fit for data plus visual design, beyond only topo; wave mark can read as water/weather until refined. |
| **H — Panorama** | [SVG](concepts/round-2/h-panorama.svg) | Indigo, lavender and warm light; editorial type with layered mountain illustration. | Most atmospheric; risks looking like travel software and must not imply a 3D tool is already available. |

## Recommendation

Shortlist **D and G** for a high-end cartographic design application, with **F** as the
strongest pragmatic website alternative. G is the best overall extension of the product
ambition beyond terrain: natural landform color, a calm editorial surface and enough
range for thematic maps and vector design. D is more restrained and alpine. E is the
best choice if a recognizable classic topo identity matters most. H works especially
well as a campaign or illustration direction, less well as the sole product identity.

A useful combination is **D's quiet page typography + G's natural-color map imagery**.
Select one primary identity before refining symbols; combining all five palettes and
marks would erase the hierarchy these sources teach.

## Production follow-through

- The first round A–C remains available in [directions.svg](concepts/directions.svg).
  The prior recommendation of A is historical; no owner choice has been made.
- #649 will refine the selected mark, create small-size/monochrome versions and perform
  contrast/asset licensing checks. These sketches do not complete that issue.
- Boards use DejaVu Sans/Serif references for reproducible review rendering, with no
  font files embedded. Production fonts remain a separate choice under #649.
- #650 replaces concept art with permissioned real maps/screenshots and artifact-specific
  capability evidence. Do not use these boards to claim an app-rendered result.
- No imagery, source-map geometry, institutional emblems or third-party font files were
  copied. Inspiration is not affiliation or endorsement.
- Owner decision requested: shortlist two letters (A–H), then identify preferred
  typography, palette, mark and map treatment. Record the actual response in #648's brief.

Validation: SVGs parsed as XML, checked for scripts/external resources, rendered with
Inkscape and reviewed for layout. No live browser, app tests, signup or release work
is represented. The PR remains draft and the milestone remains open.
