# Terrain export and future ImageItem consumers

`engine/crates/carto-render/tests/fixtures/terrain_image.rs` supplies a small,
backend-neutral display list. The raster and SVG contract test is
`terrain_image_handoff.rs`; a future PDF writer can reuse `scene()` and `SIZE`
without opening a DEM or evaluating a terrain pipeline. No PDF writer is added.

The 64×48-point scene contains one 4×4 unpremultiplied sRGB RGBA8 image at
`[8, 8, 48, 32]`, in a named clipped group with opacity 0.5, followed by a named,
editable black contour path. Literal controls distinguish half-transparent red,
opaque blue, missing/transparent coverage, clipping and vector order. Apply
image alpha and group alpha exactly once. Preserve the image's non-square
placement and named vector structure. PDF clipping must use an isolated
transparency group, as documented by `display_list::Group`; a clip alone does
not provide SVG/Skia isolation.

This synthetic IR handoff tests the backend contract. Real immutable-job,
physical-DPI, source-nodata, shared color sampling, georeferencing and output
publication checks live in `carto-session/src/map_export/`. A UInt16 output
container does not add precision to the RGBA8 terrain input. Neither this fixture
nor metadata tests substitute for the independent QGIS/native acceptance gate.

`adapter_fixture.rs` supplies a small managed-source package for the actual CLI
and FFI export comparisons against immutable Session output. Each comparison
checks decoded pixels and georeferencing, not encoder-byte coincidence; a newer
FFI document edit must leave the published job unchanged. The package inputs
and Undo history are checked separately from output success.


The immutable-job DPI oracle in `map_export/dpi_tests.rs` fixes a fractional
400×200 m EPSG:2056 extent, 100×50 mm page, 1 m processing grid, map scale 1:4000,
and Final quality. At 150/300/600 DPI it independently checks dimensions,
physical feather width, literal flat-light and tint colors, one-time layer
opacity, and exact horizontal strip-row equality. The half-plane mask uses a
finite sigma-8 m, radius-24 m Gaussian. Its independent 10–90% transition width
is 20.444569345247256 m; pixel spacing and ±2 straight RGBA8 channel codes bound
the decoded crossing estimate.

Cross-DPI comparison independently integrates the higher-resolution profile over
the same physical 150-DPI pixel footprints in linear-premultiplied space. The
fixture is constant north/south, so this equals two-dimensional area reduction.
The bound is fixed from two ±2-code quantization allowances, the maximum sRGB
decode derivative 2.275, and the Gaussian's maximum slope
0.04997675360149001/m. It also accounts for centre-versus-area sampling using the
actual coarse and fine physical pixel spacings. Alpha is compared within 1e-12;
the RGB bound is at most 0.023 in linear-premultiplied units. Literal control
pixels and exact strip seams impose the tighter local gates separately. This is
a synthetic physical-layout gate, not QGIS or real-landscape visual approval.

The test exposed two source defects before acceptance: mask preparation nested
its transaction inside the export snapshot, and four-product color interpolation
moved constant alpha 0.5 across an RGBA8 rounding tie. Mask and overlay reads now
share the typed transaction owner. Bilinear difference-form interpolation and
area reference/difference accumulation preserve constant components, while
missing donors remain transparent and independently checked geometric coverage
is retained. Neither sampler renormalizes to only valid donors.


The bounded path applies to terrain maps and explicitly requested physical SVG
pages. Terrain-free CLI/native maps keep the M1 exporter and its broader SVG
asset/vector-tile capabilities. The bounded terrain path rejects live vector
tiles and SVG constructs whose expansion is not admitted (such as `use`, embedded
images and filters); import a static vector snapshot or use supported primitive
marker assets. This is an explicit error, never a silently missing layer.

For SVG without `--page`, `--width/--height --unit px` retain the requested CSS
pixel size (96 px/in); pt/mm scene sizes retain point units (72 pt/in). With
terrain, the physical page/viewBox is in points and `--dpi` controls embedded
image sampling only. `--page` always specifies physical millimetres, independent
of the emitted SVG width/height unit. The M1 SVG route retains its original scene
viewBox and CSS sizing exactly.
