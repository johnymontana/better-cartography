# Terrain tint V1 reference

Tint maps an explicit metre elevation field to linear premultiplied color. It
never accepts scalar hillshade as elevation. `TintV1` persists ordered f64 metre
stops, normalized unassociated sRGB RGBA, continuous/stepped selection and a
finite reference elevation. The version fixes interpolation in linear sRGB and
endpoint clamping. See ADR 0009 for the exact arithmetic and admission rules.

## Reproducible graphs

`testdata/terrain/tint-reference/continuous.json` and `stepped.json` contain six
stops from −1000 to 4500 metres relative to reference zero. They are editable
examples, not an official Swiss palette or a claim that negative land is water.
`shade-composition.json` adds Classic shade and explicit `ModulateColorV1`.
Modulation changes RGB while retaining the tint's coverage; missing shade support
preserves tint. Ordinary Blend Multiply retains its existing source-over meaning.
A water polygon is a separate mask and is not inferred from elevation sign.

Known literal cases in `carto-terrain/src/tint.rs` check sRGB decoding,
premultiplication before interpolation, transparent-stop behavior, midpoint and
endpoint values, below-reference samples and lower-stop stepped ties. The core
contract tests reject malformed ramps. Session and FFI tests cover typed edits,
exact stop/reference persistence, presets, Undo/Redo and Save As with unchanged
managed source bytes.

`carto-terrain/tests/tint_quality.rs` exercises missing/filled samples, partial
alpha, explicit relief modulation and reversed tile traversal. Native kernel
tests cover transition quantization, precision refusal, memory admission,
allocation/command failures, cancellation, 4096 stops, multiple dispatches and
warm-cache pressure. `carto-data/tests/terrain_tint.rs` runs the pinned Mattertal
and Somme DEMs through continuous, stepped and modulated graphs. It compares
normalized CPU/Metal values at 1e-4, exact full/partition output on each backend,
source bytes and preservation of tint where physical shade support is missing.

`carto-terrain/tests/tint_masks.rs` composes explicit polygon coverage, ground
feathering, scalar relief flattening and partial-alpha tint modulation. An
independent direct two-dimensional Gaussian oracle checks neutral lake interiors,
coverage/provenance, nodata and fringe bounds. CPU reverse partitions are exact;
actual Metal and selective cache tests cover polygon edits/restoration and changes
between canonical CPU and native ancestors. These checks establish float color
composition, not display resampling or the final shoreline pixel budget.

Run from `engine/` with the fetched fixtures and an actual Metal device:

```sh
CARTO_REQUIRE_GPU=1 CARTO_REQUIRE_TERRAIN_FIXTURES=1 cargo test --workspace
```

Auto reports canonical CPU preparation for computed elevation ancestors whose
rounding a ramp can amplify. RequireMetal refuses such a graph before source
reads. Original Elevation can run directly on Metal within the documented
precision admission. A mixed graph must not be described as a wholly GPU run.

## Acceptance still owed downstream

These tests establish numeric behavior only after they have actually run. Issue
#314 stays open through the #35 visible flat-water/tint composition and
#315 fixed-map-scale 150/300/600-dpi export comparisons. The native inspector
presentation belongs to #36. Final Swiss-style appearance and the two-cartographer
comparison remain #40 gates; a passing color kernel is not their substitute.
