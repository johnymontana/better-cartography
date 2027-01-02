<h1 align="center">
  <picture>
    <source media="(max-width: 680px)" srcset="docs/images/better-cartography-small.webp">
    <img src="docs/images/better-cartography.webp" alt="Better Cartography" width="100%">
  </picture>
</h1>

<p align="center">
  <a href="#what-you-can-do-today">Features</a> ·
  <a href="#status">Status</a> ·
  <a href="#download">Download</a> ·
  <a href="#building">Build</a> ·
  <a href="docs/data-and-terrain.md">CLI guide</a>
</p>

**Better Cartography** is a native Mac app for making maps. Combine geographic data
with shaded relief, style roads and rivers, place labels, and lay out a page for print.
The map and the page live together in one `.bcarto` document, and an optional assistant
runs entirely on your Mac.

**Apple silicon · macOS 27 or later**

![The Tetons sample in the Workbench: layers on the left, rivers over shaded relief, and the river stroke open in the Style inspector](docs/images/studio/workbench.jpg)

One window has three modes. **Workbench** (⌘1) holds layers, data, tools and the inspector.
**Drawing Board** (⌘2) clears the panels for drawing and lettering. **Proof Room** (⌘3)
reviews a map or page before you export it.

## What you can do today

### Find data and know what you are adding

**View → Catalog** searches offline and compares resolution, coverage, licence and download
size before anything is fetched. Sources include Overture, Natural Earth, OpenStreetMap, USGS
3DEP, Copernicus, GEBCO, Sentinel-2, NAIP, US Census, HydroSHEDS and WorldCover. You can also
connect your own STAC, WMS, WMTS, WFS, OGC API and ArcGIS services.

![Catalog results for the Tetons with source specifications and an acquisition plan](docs/images/studio/catalog.jpg)

Your own files work too: GeoPackage, GeoParquet, FileGDB, Shapefile, GeoJSON, KML, GPX, CSV,
worksheets and GeoTIFF. Inspect tables, fields and coordinate systems before importing.
Each layer keeps its source, licence and credit.

### Shape terrain and analyse

- **Relief and contours.** Set light direction and exaggeration, generate contours and slope or
  aspect classes, and review the result before adding it.
- **Geoprocessing.** Clip, buffer, dissolve, join, repair and measure. Saved recipes show when an
  input has changed.
- **Classification.** Build choropleths and proportional symbols, with the distribution and the
  legend beside them.

### Style and letter by hand

Stack strokes and fills, drive any property with SQL, and set rules by scale. In Drawing Board,
move, rotate or pin a single name. Redraw a feature for one scale without touching its source
geometry.

![Drawing Board with the label for Moose selected and its text, rotation and pin controls open](docs/images/studio/label.jpg)

### Compose a page and check it for print

Lay out map frames, legends, scale bars, grids, locators and inset maps with editable type and
vector artwork. Compare two treatments side by side, proof them in CMYK, inspect the plates and
fix what preflight finds.

| Compare two treatments | Proof for press |
| --- | --- |
| ![Two title treatments of the same page side by side in the Proof Room](docs/images/studio/compare-titles.jpg) | ![Document colors beside a generic CMYK soft proof, with ink separations](docs/images/studio/print-proof.jpg) |

Export maps as PNG, JPEG, GeoTIFF or SVG, pages as PDF, PDF/X-4, PNG, SVG or GeoTIFF, and layers as
GeoPackage, GeoJSON or CSV.

### Ask the on-device assistant

A model is optional. Choose one in **Better Cartography → Models…**, then press ⌘K. The
assistant follows bundled cartography playbooks for tasks such as choosing a projection,
finding a missing label or checking a page for print. It proposes changes you can compare,
apply or discard, and it asks before it writes a file. Models misread requests, especially long
ones, so check the **Engine result** and the map.

### Script it

The `carto` command line tool creates, styles, renders and exports the same documents.

## Status

The app is in beta. The table follows the
[GitHub milestones](https://github.com/johnymontana/better-cartography/milestones) as of
January 2, 2027.

| | Area | State |
| --- | --- | --- |
| ✅ | [Styling and labels](docs/m1-status.md), [terrain](docs/m2-status.md) | Done |
| ✅ | [Data acquisition](docs/m4-status.md) and Catalog | Built. The owner's acceptance walk is open. |
| ✅ | [On-device assistant](docs/m3.1-status.md) | Built. Owner acceptance and model qualification are open. |
| ✅ | [Three-mode Studio window](docs/design/studio-roadmap.md) | Built. Owner acceptance is open. |
| ✅ | [Pages, illustration and print](docs/m5-status.md) | Built. Independent PDF/X-4 validation and a print-shop check are open. |
| 🚧 | [Assistant playbooks](docs/m5.2-status.md) | Most are built. The last set and the cartographer reviews remain. |
| 🚧 | [Data and production workflows](docs/m5.5-status.md) | Most are built. Gazetteers, geospatial PDF and integrated qualification remain. |
| 🚧 | [3D scenes](docs/3d-status.md) | You can open and inspect scenes. Creating and publishing them is in development and switched off in release builds. |
| 🚧 | [iPhone and iPad apps](docs/ios-status.md) | Foundations only. The Reader and iPad apps show empty screens. |
| 🗓 | Studio production | Reusable templates, atlases, batch revisions and PDF, EPS and AI import |
| 🗓 | Terrain v2 | A non-destructive retouch brush for relief |
| 🗓 | 1.0 | Automatic updates, accessibility qualification and a wider beta |

![A 3D scene of the east face of the Tetons with lakes and elevation tint, in a development build](docs/images/studio/scene.jpg)

*A 3D scene in a development build.*

## Download

[Releases](https://github.com/johnymontana/better-cartography/releases) has the prebuilt apps.
The newest is the [M4 preview (0.5.0)](https://github.com/johnymontana/better-cartography/releases/tag/v0.5.0-m4).
It predates the Studio window, is ad-hoc signed and is not notarized, so follow its
[installation instructions](docs/releases/m4-preview.md). A Developer ID signed and notarized
[0.6.0 beta](docs/releases/0.6.0-beta.1.md) is in preparation. Until it is out, build from
source for everything shown above.

To start, choose **Window → Welcome → Open Sample**. Each opening makes a fresh copy of the Tetons map.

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

## More

- **Contributing** · [Start here](AGENTS.md) · [Product plan](PLAN.md) · [Architecture decisions](docs/adr/) · [Releasing](docs/releasing.md)
- **Earlier previews** · [M1](docs/releases/m1-preview.md) · [M2](docs/releases/m2-preview.md) · [M3](docs/releases/m3-preview.md) · [M4](docs/releases/m4-preview.md)
- **Changes** · [Changelog](CHANGELOG.md)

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
| [deps/](deps/) | Pinned GDAL, PROJ, GEOS and DuckDB builds for the distributed apps |
| [schemas/](schemas/) | Project and style schemas and the capability manifest |
| [testdata/](testdata/) | Fixtures and download scripts, with terms per dataset |
| [docs/](docs/) | Guides, release notes, QA records and architecture decisions |
| [vendor/](vendor/) | Patched dependencies under their upstream licenses |

</details>
