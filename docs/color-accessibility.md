# Review a map without hue

In Assistant with full tool access, ask “Will this still work in black and
white?” Select **Review current map** under the delivered skill. Set the
target width and height in pixels and render. Switch between the original
and each simulation at the same size. Scroll to compare narrow lines,
small labels, adjacent classes and intersections. In Layout, compare the
linked legend's names, order, symbols and line widths with the features.
Opening a past conversation and selecting this control renders the current
view. The proof is a local snapshot. Render again after a pan or edit.

## Method and limits

The local map preview uses the same bounded Final terrain path as
`render.png.render`. It renders on white at 72 dpi, from 64 to 1024 pixels
per side. One source pixel occupies one layout point in the sheet. The
map already contains any labels, halos, transparent fills and backgrounds
that the renderer drew. Core Image interprets the encoded pixels as sRGB
and performs the following transformations in linear sRGB.

* Grayscale repeats relative luminance, 0.2126 R + 0.7152 G + 0.0722 B,
  in all three channels.
* Protan, deutan and tritan use the corresponding severity 1.0 matrices
  from Machado, Oliveira and Fernandes, [A Physiologically-based Model
  for Simulation of Color Vision Deficiency](https://doi.org/10.1109/TVCG.2009.113)
  (2009). Coefficients are embedded in AgentColorProof.swift.
* Results are clipped to the display gamut and encoded as 8-bit sRGB.

Record the revision, extent, size, medium and mode, then the specific
confusions a reviewer found. Include the legend and check both light
and dark backgrounds. Missing or failed modes remain unverified. Screen
approximations cannot establish readability for every reader, a press
result or accessibility compliance. Obtain a physical proof at final size
for print. See [label placement](label-placement.md) and
[the production profile](adr/0016-pdf-x-4-production-profile.md).

## Controlled comparison

The CLI pair uses the Countries fixture to inspect two border rules and
their linked legend. The native smoke uses those symbols on two fictional
trails over the bundled Tetons relief. North and South are both 2 pt solid
lines in the first treatment. Their nominal red and green values yield
grays about one code value apart. The second treatment retains both hues
and the same rule order. South is 3.5 pt with 10 pt dashes and 8 pt gaps.
Dark text with a white halo replaces pale text. These are separate test
setups. The inspection never edits the map.

The Mac smoke captures the original and revised views and linked samples
in color-accessibility.png and the three additional simulations for each map.
Compare the paths and text visually before accepting the change. The
automated checks cover delivery, actual styles, legend identity, unchanged
document state and pixel transforms. They do not assess perception.
