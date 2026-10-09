# Engine

Rust workspace for the Better Cartography engine. Apache-2.0.

| Crate | Role |
|-------|------|
| `carto-core` | Project, layer and style model; display-list IR; command/undo; `.bcarto` package I/O. No native deps. |
| `carto-data` | DuckDB (+spatial) project database, GDAL raster/vector access, imports. |
| `carto-render` | Scene building (DB → display list), the canvas scene cache and Skia backends (raster/PNG and Metal now; PDF, SVG later). |
| `carto-labels` | Label candidate placement with R-tree collision. |
| `carto-terrain` | DEM grids and CPU reference relief shading; Metal kernels arrive in M2. |
| `carto-session` | One open project: project + history + database + render. Shared by the FFI and the CLI. |
| `carto-ffi` | UniFFI bindings exposing `Engine` to Swift. |
| `carto-cli` | `carto` command line: new/add/layers/style/crs/import/sql/info/render. |
| `uniffi-bindgen` | Binary used by `scripts/build-engine.sh` to generate Swift bindings. |
| `carto-testkit` | Test support (dev-dependency only, unpublished): golden-image and normalized-SVG snapshot assertions. |

```sh
cargo build && cargo test
cargo run -p carto-cli -- --help
```

`carto render --gpu` draws the same PNG through the Metal backend into an offscreen
texture; it needs the `offscreen` feature of `carto-render` and `carto-session`, which
only the CLI enables (the app draws into its own `MTKView` textures).

Tests that need a Metal device (`carto-render::metal`, the canvas tests in
`carto-session`) print `skipped <test>: no Metal device` and pass on machines
without one. `CARTO_REQUIRE_GPU=1` turns that skip into a failure; `make test`
sets it, since development Macs have a GPU.

Text in the display list (`TextItem`) is shaped with Skia's SkParagraph against the
system font manager, so any installed font works, variable axes and OpenType features
included; the glyphs are placed on a straight baseline or along a path and drawn halo
first, then fill. `cargo run -p carto-render --example text_sample -- out.png` renders
a sheet of samples. Tests that name a font (Georgia, Skia, a font with an fi ligature)
print `skipped: …` and pass where it is not installed; every Mac has them.

## Golden images and SVG snapshots

`carto-render/tests/golden.rs` renders small inline fixtures (polygons with a hole,
solid and dashed lines, point markers; Web Mercator and Equal Earth) at 320×200 and
compares them with the PNGs in `carto-render/tests/golden/` through
`carto_testkit::golden::assert_png`. The score is a perceptual DSSIM (multi-scale SSIM
per 64×64 tile, worst tile wins) and fails above `golden::THRESHOLD` (0.02): a stroke one
pixel wider or a missing marker fails, anti-aliasing noise passes, and calibration tests
in the same file hold the threshold to that. SVG writer output is compared after
`carto_testkit::svg::normalize` with `svg::assert_snapshot`.

```sh
cargo test -p carto-render --test golden                   # compare
UPDATE_GOLDEN=1 cargo test -p carto-render --test golden   # rewrite the references
```

Look at rewritten references before committing them. A failure writes
`<name>.actual.png` and `<name>.diff.png` (the reference dimmed, differing pixels in
red) to `engine/target/golden-diffs/`, which CI uploads as the `golden-diffs` artifact.
