# 0015. Page and artwork coordinates

Status: accepted
Date: 2026-10-26

## Context

M5 slices for pages and art, frames, transforms and hit tests, furniture, page export, rotation and
georeferenced export run in parallel and need one answer to: which space a stored number is in, its
unit, which way y and positive angles point, the order of a transform's parts, and what happens to
artwork when a frame's scale, CRS, rotation or size changes (#366, #171). Today
`carto_render::Viewport` maps a CRS extent to y-down pixels (`to_px`) and counts one viewport pixel as
one point (`scale_denominator`); `map_export::ExportLayout::geo_transform` writes an unrotated GDAL
geotransform; marker and label rotations are degrees clockwise.

## Decision

**Spaces.** Every stored coordinate is in exactly one of these:

1. *Source*: a layer's geometry in its own CRS. Never rewritten by layout, scale or rotation.
2. *Frame CRS*: the frame's CRS (the project CRS until #850 adds `view.crs`); layers are reprojected
   into it as today. In every CRS x is easting or longitude and y northing or latitude (`always_xy`,
   ADR 0014's `lon_lat`), whatever the EPSG axis order says.
3. *Frame-local points*: origin at the top-left corner of the frame's unrotated box, x right, y down,
   0..`w` × 0..`h`. The frame's view places its map content here (below).
4. *Page points*: origin at the trim box's top-left corner, x right, y down; bleed runs from
   `-bleed_pt` to `size_pt + bleed_pt`. `margins_pt` is `[top, right, bottom, left]` inward from the
   trim; a `horizontal` `Guide` lies at y = `position_pt`, a `vertical` one at x = `position_pt`.
5. *Output*: device pixels, SVG user units or PDF user space, derived at export only.

**Units.** The model stores points (1 pt = 1/72 in) as `f64`: page size, margins, bleed, guides, the
translation of `ArtNode.transform`, kind geometry, stroke widths and text sizes. mm and in convert
once on input (`PT_PER_MM = 72/25.4`, `PT_PER_IN = 72`); nothing is rounded on storage or snapped
except by an explicit user snap. The display-list IR carries `f32` points (step 0.00024 pt at A0's
3370 pt). px exists only at output: px = pt × dpi / 72, an image being `round(size_pt × dpi / 72)`
px per axis as `ExportSize::Page` does today. Zoom and DPI are a `ViewTransform` from points to
pixels and are never written into a `Page` or `ArtNode`.

**Transforms.** `ArtNode.transform = [a, b, c, d, e, f]` maps the node's local space to its parent's
(the page; a group or frame once those exist): x' = a·x + c·y + e, y' = b·x + d·y + f, the
CoreGraphics, SVG `matrix()` and PDF `cm` order. A nested node's page transform is parent · … · node.
The local origin is (0, 0); for `ArtKind::Rect` it is the top-left corner, `local_bounds` being
`[0, 0, w, h]`. From parts, M = T · R · S about the node origin, scale (`sx`, `sy`; negative
reflects) first, then rotation θ, then translation (e, f): a = sx·cos θ, b = sx·sin θ,
c = −sy·sin θ, d = sy·cos θ; with y down, positive θ is clockwise on the page. Rotating about a
parent-space point p gives T(p) · R · T(−p) · M. Reading back: θ = atan2(b, a), sx = hypot(a, b),
sy = (a·d − b·c) / sx; any residual is shear, kept but not offered in the inspector. A zero
determinant or a non-finite entry is refused, and so (#840) is any of `a`…`f` above
`MAX_ART_EXTENT_PT` (57 600 pt) in magnitude or a node whose transformed `local_bounds` corners
reach further than that from the page origin, so every value stays finite as the IR's `f32`. Stroke widths and text sizes are local and scale with
the transform, as in SVG and PDF; a resize that keeps stroke widths bakes the scale into geometry
(#846). A frame's transform is rigid (no scale or reflection): resizing changes `w`/`h`, so no
transform changes a map's scale.

**Rotation.** Stored angles (`view.rotation_deg`, label and tool angles) are `f64` degrees, positive
clockwise on the page, kept as given and used modulo 360 (390° draws as 30°). Three rotations stay
distinct: a node's transform turns its box on the page; a frame's `view.rotation_deg` turns the map
inside the box (grid north then points that many degrees clockwise from the box's up);
`project.view.rotation_deg` belongs to the main map view, not to a frame. Grid north on the page is
the frame node's rotation plus `view.rotation_deg`. The meridian convergence γ of the frame CRS at the
reference point is positive when grid north lies east (clockwise) of true north; true north on the
page is grid north − γ. Terrain light stays relative to processing-grid north.

**Frame view.** A frame with `view {center: [Cx, Cy], scale_denominator: S, rotation_deg: θ}` and a
`w` × `h` pt box maps a frame-CRS point (X, Y) to frame-local
[u, v] = [w/2, h/2] + Rθ · [(X − Cx)/m, −(Y − Cy)/m], Rθ = [[cos θ, −sin θ], [sin θ, cos θ]], where
m = S × 0.0254 / 72 CRS units per point (for a geographic CRS divided by `degrees_per_unit` × 111 320,
as `Viewport::scale_denominator` does). S is nominal, in CRS units; true ground scale is furniture's
job (#853). The frame's scene is built for a `w` × `h` point `Viewport` and placed by the frame's
transform; hit tests invert the same chain.

**Binding classes.** Where a node's position comes from:

- *Page-bound*: a child of the page, transform in page points. Unchanged by any frame's scale, CRS,
  rotation or size, and by zoom and DPI. Titles, text blocks, page decoration.
- *Frame-bound*: a child of a frame (once frames can hold children), transform in frame-local points.
  It moves and turns with the frame's transform, keeps its offset from the frame's top-left corner
  on resize, and ignores the map's scale, CRS and view rotation. Inset captions, neatline ornaments.
- *Geo-anchored*: an anchor `{crs, x, y}` in the CRS it was placed in plus `offset_pt: [dx, dy]` in
  frame-local axes; its position is the anchor taken to the frame CRS, then through the view, plus the
  offset. A scale change moves the anchor and keeps the offset exactly; a CRS change reprojects the
  stored anchor without rewriting it; a view rotation moves the anchor with the map but does not turn
  the offset (upright, like labels); a resize keeps it on its ground position because centre and scale
  stay fixed (a fit-extent policy recomputes the scale). It draws inside the frame clip. Callouts,
  map-anchored symbols and the `offset_pt` of feature overrides (#876) use this class.
- Linking is not binding: a scale bar, legend or north arrow names a frame (`frame: ArtId`) for its
  content but is page-bound unless it is a frame's child.

**Output.** PNG: pixel = (page point + bleed when bleed is exported) × dpi / 72. SVG: user units are
points, y down, `viewBox` the trim box (or the media box with bleed), no flip. PDF: y up from the
media box's bottom left; with bleed b and trim W × H, MediaBox `[0 0 W+2b H+2b]`, TrimBox
`[b b W+b H+b]`, and the content stream opens with `1 0 0 -1 b H+b cm`, so page (x, y) lands at PDF
(x + b, H + b − y); text and images apply their own local flip. A frame exported alone at `dpi`
(axes along its box, θ its `view.rotation_deg`) is georeferenced with pixel size g = m × 72 / dpi,
top-left corner (X0, Y0) = (Cx, Cy) + m·(−w/2·cos θ − h/2·sin θ, −w/2·sin θ + h/2·cos θ) and GDAL
geotransform `[X0, g cos θ, g sin θ, Y0, g sin θ, −g cos θ]`; the world file is
`[gt1, gt4, gt2, gt5]` plus the top-left pixel's centre, as `world_file_text` writes today, and θ = 0
gives today's `ExportLayout::geo_transform`. A page with more than one frame gets no georeference
(#898).

### Worked examples

Tests cite these by id (`ADR0015-E3`). Setup: A4 portrait, 595.276 × 841.890 pt; a frame translated
to (20 mm, 20 mm) = (56.693, 56.693) pt, box 288 × 216 pt (101.6 × 76.2 mm), view centre 11° E 47° N;
an anchor at 11.01° E 47.005° N with `offset_pt` (3 mm, 0) = (8.504, 0). CRS values from PROJ 9.8.1
(`cs2cs`); points rounded to 0.001.

| id | case | in frame CRS | frame-local (u, v) | page | page with offset |
|---|---|---|---|---|---|
| E1 | page-bound item at (23 mm, 20 mm), any scale or CRS | — | — | (65.197, 56.693) | — |
| E2 | anchor, EPSG:32632, 1:25 000 (m = 8.819444) | centre (652049.037, 5207105.327), Δ (745.962, 575.073) | (228.582, 42.795) | (285.274, 99.488) | (293.778, 99.488) |
| E3 | as E2 at 1:250 000 | same | (152.458, 101.479) | (209.151, 158.172) | (217.655, 158.172) |
| E4 | anchor, EPSG:3857, 1:25 000 | centre (1224514.399, 5942074.072), Δ (1113.195, 816.165) | (270.221, 15.458) | (326.913, 72.151) | (335.417, 72.151) |
| E5 | as E4 at 1:250 000 | same | (156.622, 98.746) | (213.315, 155.439) | (221.819, 155.439) |
| E6 | E2 with `view.rotation_deg` 30 | same as E2 | (249.852, 93.821) | (306.545, 150.514) | (315.049, 150.514) |

E1 stays 3 mm right of the frame corner at any scale or CRS; the anchor falls tenfold closer to the
centre from E2 to E3 while its offset stays 8.504 pt.

- **E7 transform order.** T(56.693, 56.693) · R(30°) · S(2, 1) =
  `[1.732051, 1.0, -0.5, 0.866025, 56.692913, 56.692913]`; local (10, 0) → page (74.013, 66.693),
  below and right of the origin: clockwise.
- **E8 PDF flip.** The A4 page with b = 3 mm: MediaBox `[0 0 612.283 858.898]`, TrimBox
  `[8.504 8.504 603.780 850.394]`, `1 0 0 -1 8.504 850.394 cm`; page (56.693, 56.693) → PDF
  (65.197, 793.701).
- **E9 pixels.** At 300 dpi: A4 2480 × 3508 px; 3 mm 35.433 px; E2's frame 1200 × 900, g = 2.116667 m.
- **E10 world file, 0°.** E2's frame at 300 dpi: geotransform `[650779.036943, 2.116667, 0,
  5208057.827141, 0, -2.116667]`; world file `2.116667 0 0 -2.116667 650780.095276 5208056.768808`.
- **E11 world file, 30°.** E10 with θ = 30: geotransform
  `[650472.934680, 1.833087, 1.058333, 5207295.216338, 1.058333, -1.833087]`; world file
  `1.833087 1.058333 1.058333 -1.833087 650474.380390 5207294.828961`; pixel (600, 450) maps back to
  the view centre in both.
- **E12 convergence.** EPSG:32632 at 11° E 47° N: γ = +1.463° (central meridian 9° E); on E6's frame
  grid north is 30° and true north 28.537° clockwise from page up.

## Alternatives considered

- PDF's y-up origin: every current consumer (`Viewport::to_px`, SVG, Skia, flipped CoreGraphics
  views) is y down; one flip at PDF output is simpler than one everywhere else.
- Storing mm or a rounding grid: every backend consumes points; lengths would round-trip lossily.
- A decomposed `{x, y, rotation, scale}`: cannot hold a composed transform or a reflection exactly.
- Counter-clockwise angles, or geo-anchored art stored in page points: every engine rotation is
  already clockwise (markers, `LabelOverride`); page-stored anchors drift when scale or CRS changes.

## Consequences

#837's model follows it (`Page`, `Guide`, `ArtNode.transform`, `local_bounds`). #844/#850 use the frame
view equation; #846 composes in this order and hit-tests through the inverse; #840/#848 apply the
pixel and PDF rules; #895/#898 the rotation sign and geotransform. The examples become test fixtures;
a slice needing another space or sign amends this ADR first. Groups, frames and anchors add parent
kinds and fields without changing an equation here.

## Studio screen proofs · 2026-12-30

The [comparison contract](../design/studio.md#proof-room) applies the same page geometry, camera and backing scale to the document and proof. When a terrain sheet exceeds the screen budget, the pair and visible plate sampler share the reduced scale. A full-resolution retry applies to both. The change affects screen sampling only. It leaves page points, frame transforms, export DPI and physical output dimensions intact. A screen proof cannot establish [PDF/X-4 conformance](0016-pdf-x-4-production-profile.md).
