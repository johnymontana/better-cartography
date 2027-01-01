<h1 align="center">
  <picture>
    <source media="(max-width: 680px)" srcset="docs/images/better-cartography-small.webp">
    <img src="docs/images/better-cartography.webp" alt="Better Cartography" width="100%">
  </picture>
</h1>

<p align="center">
  <a href="#feature-tour">Tour</a> ·
  <a href="#mac-preview">Mac preview</a> ·
  <a href="#building">Build</a> ·
  <a href="design/studio-v1/README.md">Studio design study</a> ·
  <a href="docs/data-and-terrain.md">CLI guide</a>
</p>

**Better Cartography** is a native Mac app for making maps. Combine geographic data
with shaded relief, style roads and rivers, place labels, and lay out a page for print.
The map and the page live together in one `.bcarto` document.

**Apple silicon · macOS 27 or later**<br>
The tour covers the [source build](#building), including features added since the [M4 preview](#mac-preview).

![The Tetons sample in Better Cartography with Relief selected, Jackson Lake in blue, and labeled rivers and towns over shaded terrain](docs/releases/images/beta-0.5-sample.png)

## Feature tour

### Try the Tetons map

1. Choose **Window → Welcome → Open Sample**. Each copy starts with four layers.
2. Toggle **Relief** to see how the Snake River follows the valley floor. Turn it back on
   and adjust its opacity until the place names stand out.
3. Select **Relief** and choose **File → Generate Contours…**. Try a 100 m interval with
   a heavier line every fifth contour. Click **Run**, review the count, then **Add to Map**.
4. Save your copy and choose **File → Export…** for PNG, GeoTIFF, JPEG or SVG.

### Check a dataset before adding it

Open **View → Catalog** to compare coverage, licensing and download requirements.
Try Natural Earth countries or search for elevation data. Here the Catalog flags
a Montana fire lookout inventory because the reuse terms and coordinate datum
are unverified. The separate USGS dataset is available to add.

![The Catalog outlines the requested area on the project map and explains why the Forest Fire Lookout Association inventory cannot be added](docs/images/lookout-blocked-source.jpg)

For US states and territories, choose **Administrative Boundaries → United
States → ADM1 · Compare**. The gbOpen files represent 2018 and were built on
6 November 2026. Choose full or simplified geometry, review the Census Bureau
viewpoint, then keep whole units or cut them to your area. **Add to Map**
downloads the pinned file. Place the displayed geoBoundaries credit on a
printed map. GADM stays visible for comparison. Its terms require prior
permission for commercial use or redistribution, and the app has no verified
permission for this edition.

### Shape the terrain and style the map

In **View → Geoprocessing**, choose **Build Terrain Surface** to set the light direction,
vertical exaggeration and contour interval. Review the hillshade and contour count
together before adding both layers. Reopen the recipe from the layer to try different settings.

<p align="center">
  <a href="docs/images/terrain-recipe-preview.jpg"><img src="docs/images/terrain-recipe-preview.jpg" width="60%" alt="The Tetons terrain recipe previews shaded relief and reports 884 contours at 100 m intervals"></a>
  <a href="docs/qa/terrain-contour-export-evidence/outputs/Alps%20detail.png"><img src="docs/qa/terrain-contour-export-evidence/outputs/Alps%20detail.png" width="37.6%" alt="Detail from a separate Alps export with labeled contours, heavier index lines and shaded slopes"></a>
</p>

*The Tetons preview (left) and a detail from a [300 dpi contour export of the Alps](docs/qa/terrain-contour-export.md) (right).*

Style vector features by attribute with SQL expressions and set a scale range for each
rule. For contours, label lines with `display_elevation` to keep the [units you chose](docs/data-and-terrain.md#contours).
Choose **View → Labels Tool** to drag individual labels into place.

### Compose a page and check it for print

Open **View → Layout**, add a page and choose **Layout → Add Map Frame**. Use
**Add Legend** or **Add Locator Frame** to give readers context. Changes to the
map carry through to its frames.

| Draw on the page | Check the print file |
| --- | --- |
| ![Editable Osborne Fire Finder diagram with a graduated dial and two sight lines on a page beside the Layout inspector](docs/images/osborne-fire-finder.jpg) | ![The PDF/X-4 export sheet flags stale attribution and insufficient bleed and offers corrections](docs/images/print-delivery.jpg) |
| **Insert Osborne Fire Finder…** adds a diagram with editable artwork and captions. | **Layout → Export…** checks bleed and source credits before writing a multipage PDF and its manifest. |

### Ask the on-device assistant

A model is optional. Choose **Better Cartography → Models…** to set one up, then
**View → Show Assistant**. Ask for one change at a time, such as renaming a layer.
Inference runs on your Mac. Check the **Engine result** and the canvas after each request.

![The assistant shows the exact PNG export request for a Tetons waterways map and waits for permission to overwrite a file](docs/releases/images/beta-0.5-chat-approval.png)

In this example, you can allow or deny a file overwrite. Models can misinterpret requests,
especially those with several steps. [Read the assistant’s known limits](docs/releases/beta-0.5.md#known-limitations).

## Mac preview

[Download the M4 preview (0.5.0)](https://github.com/johnymontana/better-cartography/releases/tag/v0.5.0-m4)
for Apple silicon on macOS 27 or later. This internal prerelease is ad-hoc signed and
lacks Apple notarization. Follow the [checksum and installation instructions](docs/releases/m4-preview.md)
and review the [provider limitations](docs/releases/m4-preview.md#known-limitations).

Build from source for the latest terrain and layout tools. The screenshots above come
from running Mac builds, including the earlier Beta 0.5 interface for the sample and
assistant. The banner is an illustration.

## Building

Use an Apple silicon Mac with macOS 27 or later, Xcode 27, Homebrew, Python 3 and
[rustup](https://rustup.rs/). The [toolchain file](rust-toolchain.toml) pins Rust.
Run these commands from the repository root.

```sh
xcodebuild -downloadComponent MetalToolchain
brew install gdal proj geos pkgconf cmake ninja xcodegen duckdb
make duckdb-extensions
python3 scripts/prepare-beta-sample.py --fetch-inputs
make run
```

The sample preparation script downloads and verifies a 51.4 MB USGS elevation file.
After that, the sample opens offline. `make run` builds the Rust framework, generates
Swift bindings and the Xcode project, and launches the app.

External projection grids require **PROJ 9.8.1**. Homebrew may install a newer version.
See the [CI version checks](.github/actions/native-dependencies/action.yml) and
[grid requirements](docs/adr/0009-versioned-terrain-contracts.md) before running the full suite.

<details>
<summary><strong>Build the CLI and render a Natural Earth map</strong></summary>

```sh
make fixtures
make engine
export PATH="$PWD/engine/target/debug:$PATH"
carto new /tmp/demo.bcarto --name Demo --crs EPSG:8857
carto add /tmp/demo.bcarto testdata/natural-earth/ne_110m_admin_0_countries.geojson
carto render /tmp/demo.bcarto --out /tmp/demo.png
carto export /tmp/demo.bcarto --out /tmp/demo.svg --illustrator
```

For maps with visible terrain, use `carto export`. The [data and terrain guide](docs/data-and-terrain.md)
covers imports, SQL attributes, relief presets, contours, raster and vector tiles, and PMTiles archives.

</details>

<details>
<summary><strong>Run the engine and app tests</strong></summary>

After the setup above, download the Natural Earth fixtures and run both suites.

```sh
make fixtures
make test
make app-test
```

The full engine suite needs Metal and DuckDB’s HTTPFS extension. The app tests run
without launching the app. See [Build and test](AGENTS.md#build-and-test) for CI details.

</details>

## Project status

[Illustration and layout](docs/m5-status.md) are in development. The
[assistant](https://github.com/johnymontana/better-cartography/issues/50) and
[Catalog](https://github.com/johnymontana/better-cartography/issues/58) still await
final acceptance. The [notarized Beta 0.5 build](docs/releases/beta-0.5.md) is pending.

- **Milestone notes** · [Styling and labels](docs/m1-status.md) · [Terrain](docs/m2-status.md) · [Assistant preview](docs/m3-status.md) · [Full agent](docs/m3.1-status.md) · [Data acquisition](docs/m4-status.md) · [Production workflows](docs/m5.5-status.md)
- **Earlier previews** · [M1](docs/releases/m1-preview.md) · [M2](docs/releases/m2-preview.md) · [M3](docs/releases/m3-preview.md)
- **Contributing** · [Start here](AGENTS.md) · [Product plan](PLAN.md) · [Architecture decisions](docs/adr/) · [Milestones](https://github.com/johnymontana/better-cartography/milestones)

## Code and licenses

The [Rust engine](engine/) and CLI are [Apache-2.0 licensed](LICENSE).
All application source under [`app/`](app/) is proprietary. This covers the macOS app
and the [Reader and iPad authoring apps](docs/adr/0019-iphone-reader-and-ipad-authoring.md)
under [app/iOS/](app/iOS/). You can read and build the source for [personal evaluation](app/LICENSE).
Generated engine bindings and frameworks keep the engine license.
See [NOTICE](NOTICE) for third-party notices.

<details>
<summary><strong>Repository layout</strong></summary>

| Path | Contents |
| --- | --- |
| [engine/](engine/) | Rust project model, DuckDB and GDAL data layer, Skia rendering, labels, terrain, UniFFI and the `carto` CLI |
| [app/](app/) | Proprietary app sources. The Mac app uses AppKit, SwiftUI, a Metal canvas and an on-device assistant. Run `make ios-app` to build the empty Reader and iPad authoring screens for the iOS 27 simulator. |
| [ml/](ml/) | Relief-shading research and design notes |
| [skills/](skills/) and [evals/](evals/) | Cartography playbooks, agent tasks and fixtures |
| [deps/](deps/) | Static GDAL, PROJ and GEOS builds for release packaging and the DuckDB fetch script |
| [schemas/](schemas/) | Project and style schemas and the capability manifest |
| [testdata/](testdata/) | Fixtures and download scripts, with terms per dataset |
| [docs/](docs/) | Guides, release notes, QA records and architecture decisions |
| [vendor/](vendor/) | Patched dependencies under their upstream licenses |

</details>
