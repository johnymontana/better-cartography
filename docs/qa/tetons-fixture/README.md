# Tetons end-to-end fixture pack (`tetons-fixture-pack@1`)

The pinned, redistributable inputs and the reference CLI recipe for the M3 exit
demonstration (#50: "Make a Swiss-style relief map of the Tetons with towns and
rivers labeled" from a blank project) and the #48 eval corpus (#500). Both refer
to the pack as **`tetons-fixture-pack@1`**; `pack_version` in
[`testdata/tetons/sources.json`](../../../testdata/tetons/sources.json) is bumped on
any change to the AOI, CRS, sources or derived bytes.

It uses accepted M1 vector import/styling/labels and M2 local terrain import and
presets only. The recipe is the baseline a scripted agent run is compared with.

> **Status: baseline approved.** The owner approved the proposed Tetons baseline,
> USGS GNIS/NHD substitution and qualification download in the October 14, 2026
> Codex takeover. Natural Earth was not used for these vectors. Cartographic sanity
> and the real-agent demonstration remain #47/#50; baseline approval does not close them.

## Geography

| | |
|---|---|
| AOI (NAD83/WGS84 degrees) | west −111.00, south 43.45, east −110.50, north 43.95 — Jackson to Colter Bay, the Teton crest included |
| Working CRS | EPSG:26912 (NAD83 / UTM zone 12N; the DEM's datum, so no datum shift for terrain) |
| Map scale | 1:100,000 (`swiss-generalization-v1-100000`) |
| Processing grid | 30 m, `source_extent`; observed: origin (499980, 4866450), 1350 × 1856 cells ([receipt](receipt.json)) |
| Output | 800 × 1000 px portrait PNG at 72 dpi, and an Illustrator SVG of the same page |
| Layers (bottom first) | Relief (terrain), Lakes (polygons), Rivers (lines, italic labels), Towns (points, labels) |

Why not the issue's first hint (to 44.05 N / 111.05 W): it leaves 3DEP tile
n44w111 (west edge −111.00167, north edge 44.00167) and needs the 48.8 MB n45w111
tile and a two-source import for a few rows. If the owner wants that AOI, say so:
it is a second pinned source, not a quiet clip.

## Sources and licences

| ID | Source | Bytes | SHA-256 | Licence / attribution |
|---|---|---|---|---|
| `tetons-n44w111` | USGS 3DEP 1 arc-second DEM, tile n44w111 ([URL](https://prd-tnm.s3.amazonaws.com/StagedProducts/Elevation/1/TIFF/current/n44w111/USGS_1_n44w111.tif)); Float32 COG, EPSG:4269, NAVD88 metres, nodata −999999 | 51,403,376 | `ec3e6b49…afe5` | U.S. public domain. "U.S. Geological Survey, 3D Elevation Program 1 arc-second DEM, tile n44w111" |
| window | `gdal_translate -srcwin 6 186 1800 1800` (exactly the AOI; uncompressed, nodata kept) → `tetons-n44w111.tif` | 12,971,409 | `9183eb1f…171f` | as above |
| `gnis-wy` | USGS GNIS Domestic Names, Wyoming ([URL](https://prd-tnm.s3.amazonaws.com/StagedProducts/GeographicNames/DomesticNames/DomesticNames_WY_Text.zip)) | 1,006,069 | `b2a16855…a10e` | U.S. public domain. "U.S. Geological Survey, Geographic Names Information System (GNIS)" |
| `nhd-17040101` | USGS NHD HU8 17040101 Snake Headwaters GeoPackage ([URL](https://prd-tnm.s3.amazonaws.com/StagedProducts/Hydrography/NHD/HU8/GPKG/NHD_H_17040101_HU8_GPKG.zip)) | 16,855,656 | `7bda184a…aa1` | U.S. public domain. "U.S. Geological Survey, National Hydrography Dataset (NHD)" |
| `nhd-17040103` | USGS NHD HU8 17040103 GeoPackage ([URL](https://prd-tnm.s3.amazonaws.com/StagedProducts/Hydrography/NHD/HU8/GPKG/NHD_H_17040103_HU8_GPKG.zip)) | 15,702,455 | `da0dfb6f…1a63` | as above |

Full checksums, affines, Last-Modified/ETag and the licence review record are in
`sources.json`. USGS policy: data USGS authors or produces are in the U.S. public
domain; credit is requested, not required
(<https://www.usgs.gov/information-policies-and-instructions/copyrights-and-credits>).
Map credit line: *Elevation, names and hydrography: U.S. Geological Survey (3DEP, GNIS, NHD).*

### Why not Natural Earth (the issue's assumption)

Natural Earth 10m (public domain) has **no populated place within 100 km** of the
AOI (the nearest are Idaho Falls and Pocatello) and **one river** in it: the Snake
main stem, which `ne_10m_rivers_lake_centerlines` names "Columbia" (rivernum 103);
`ne_10m_rivers_north_america` adds none. A "towns and rivers labeled" map cannot
come from it. The owner-approved pack therefore uses USGS GNIS towns and NHD rivers/lakes
(also public domain, and the authoritative US sources). Natural Earth stays the
documented fallback the owner may choose instead (one mislabelled river, no towns).

## Committed subsets (`testdata/tetons/`)

| File | Features | Bytes | Recipe |
|---|---|---|---|
| `towns.geojson` | 11 GNIS Populated Places (Jackson, Wilson, Teton Village, Moose, Kelly, Colter Bay Village, Moran, …) | 2,000 | `feature_class = 'Populated Place'` |
| `rivers.geojson` | 24 named NHD flowlines, dissolved per name and HU8 (Snake River, Buffalo Fork, Pacific Creek, Gros Ventre River, …) | 75,839 | `visibilityfilter >= 1000000`, artificial paths through lakes left out, simplified 0.0001° (~10 m, 0.1 mm at 1:100,000) |
| `lakes.geojson` | 6 named lakes ≥ 1.5 km² (Jackson, Jenny, Leigh, Emma Matilda, Two Ocean, Phelps) | 41,341 | NHD FType 390, simplified 0.0001° |

All are EPSG:4326 GeoJSON produced by `ogr2ogr` from the verified archives: SQLite
SQL that names the columns `name` (non-empty), `gnis_id`, `kind`
(`populated_place`/`river`/`lake`) plus `huc8` and `areasqkm` where they apply;
`-clipsrc` to the AOI in NAD83 degrees, `-dim XY`, `-t_srs EPSG:4326` with
`PROJ_NETWORK=OFF`. The `name` column is what makes `carto add` give Towns the
places preset with labels. [`derived.json`](../../../testdata/tetons/derived.json)
records every argv, the GDAL version, the inputs and each output's bytes and SHA-256.

## Size budget

- Committed: 119 KB of vectors, 8 KB of manifest/record, one 431 KB golden PNG.
- Fetched (gitignored, `testdata/downloads/tetons/`): 85.0 MB of sources plus the
  13.0 MB window. Each source must fit `maximum_source_bytes` = 50 MiB (52,428,800),
  the terrain fixtures' cap; the DEM tile fits it by about 1 MB. Do not raise it
  silently.

## Fetch, verify, derive

```sh
python3 testdata/tetons/fetch.py                 # list pinned sources; no network
testdata/fetch.sh --tetons                     # DEM only; vectors already committed
python3 testdata/tetons/fetch.py --fetch gnis-wy nhd-17040101 nhd-17040103  # only to re-derive vectors
python3 testdata/tetons/fetch.py --verify all    # offline identity checks; fails, never skips
python3 testdata/tetons/fetch.py --derive        # offline: re-derive subsets, refuse drift from derived.json
```

`fetch.py` reuses `testdata/terrain/fetch.py`'s `download` (HTTPS only, byte-bounded,
atomic, checksum before publish), `verify_bytes`, `run` and `require_gdal` (GDAL
3.13.1), and adds a metadata check that requires the declared nodata. USGS
republishes GNIS monthly and the "current" NHD HU8 files without versioned URLs,
so a pinned checksum can stop matching: the fetch then fails rather than
accepting new bytes, and the committed subsets keep the pack usable. Re-pinning
is a new `pack_version` (`--derive --update`, review, commit).

## Reference recipe

```sh
(cd engine && cargo build -p carto-cli)
docs/qa/tetons-fixture/recipe.sh [OUT_DIR]       # CARTO=<binary> overrides engine/target/debug/carto
```

[`recipe.sh`](recipe.sh) uses existing subcommands only, never edits project JSON
and needs no external finishing:

1. `carto new T.bcarto --name "Tetons relief" --crs EPSG:26912`
2. `carto terrain project T.bcarto add --spec terrain-import.json --name Relief`
   ([`terrain-import.json.in`](terrain-import.json.in) with the absolute DEM path for
   `@DEM@`: managed copy, `source_extent` 30 m EPSG:26912 grid, footprint cubic
   resampling, 1:100,000, `expected_revision` = the window SHA-256)
3. `carto terrain project T.bcarto preset-builtin <relief> swiss-generalization-v1-100000`,
   then `validate <relief>`
4. `carto add T.bcarto lakes.geojson --name Lakes` (water preset by name)
5. `carto add T.bcarto rivers.geojson --name Rivers`, then
   `carto style set T.bcarto <rivers> --json rivers-style.json`
   ([0.8 pt #3f7fbf stroke, 8 pt italic #1f4e79 line labels with a white halo](rivers-style.json))
6. `carto add T.bcarto towns.geojson --name Towns` (places preset, labels from `name`)
7. `carto label set T.bcarto <towns> <feature> --position=-110.603,43.9055`: automatic
   placement finds no room for **Colter Bay Village** beside Jackson Lake (a label
   obstacle) and the Pilgrim Creek label, so it is pinned east of its point (with
   the engine's leader). The feature id is looked up with `carto table --filter`.
8. `carto layer move` × 4 for the drawing order Relief, Lakes, Rivers, Towns
9. `carto capability invoke T.bcarto view.extent.set_to_data`: store the native
   Zoom to Fit view so opening the package frames its data in EPSG:26912.
10. `carto export T.bcarto -o tetons-relief.png --extent all --width 800 --height 1000`
   and the same with `-o tetons-relief.svg --illustrator`

Layer ids are read from `carto layers` (field 2 is the name, the last field the
id, as in `ci.yml`). The recipe writes `receipt.json` next to its outputs: argv
(paths as `$REPO`/`$OUT`), exit codes and wall times per step, the binary SHA-256,
actual chip/Metal device names, the stored view and fit outcome, observed processing grid, output checksums,
label warnings and shared export timings. `CARTO_BUILD_COMMIT` and
`CARTO_BUILD_TREE` explicitly identify an externally built binary from its build
receipt; when omitted these fields are null. The recipe checkout commit and
clean/dirty state are recorded separately and do not identify an overridden binary.

**`carto render` is not used**: like `Session::render_png` it has no prepared
terrain scene source and draws the map without the relief (warning "layer “Relief”
requires a prepared terrain scene source"). `carto export` runs the shared
terrain-aware export (#315). Filed as #512.

## Save a named 3D scene without a page

Open the bundled Tetons sample in Studio. If using a saved project from the
recipe, choose **File › Duplicate** first. Studio can autosave edits, and a
scene requires reader version 32, or 33 once you save a named view.

1. Choose **View › 3D Scenes**, then **New 3D Scene…**. Select **Relief**, name the
   scene **Tetons · East face** and keep the full grid and 1:100,000 scale.
2. Choose **Create Scene**. In the summary, expand **Identifiers**. Rename
   the scene, then undo and redo the rename. The scene and layer IDs should
   stay the same.
3. Choose **Save a Copy…**. Open the copy offline and return to **View › 3D Scenes**.
   Check the saved name, IDs, crop in EPSG:26912 metres and
   scale. The copy should have its own document ID and still have zero pages.

The summary describes the saved composition. The existing 2D map exports
and their golden images are unchanged. On a Mac with the sample built, run
`scripts/studio-ui-smoke.sh --scenes` to capture the creation sheet and
summary and check the reopened copy.

For CLI testing, use a separate copy. Both edits write the named package in
place. Read `revision` from the latest result after each edit. Use the
document revision at the top level, distinct from a scene's revision.

```sh
carto scene list Guide.bcarto
carto scene create Guide.bcarto --layer-id "$RELIEF_ID" --name "Tetons" --expected-revision "$REVISION"
carto scene rename Guide.bcarto --scene-id "$SCENE_ID" --name "East face" --expected-revision "$NEW_REVISION"
```

## Save and recall two views of the Tetons

1. In the 3D scene, set the camera heading to 90° and depression to 25°.
   Choose **Save View…** and name it **Valley**. The first view becomes the
   destination for **Reset Camera**.
2. Change heading to 270°. Choose **Save As New View…**, name the view
   **Opposite** and turn off **Show surface colors**. Resize the window.
3. Select **Valley** and choose **Recall**. Check that the heading, visible
   width in grid metres and colors match the first pose. Recall leaves the
   document revision unchanged.
4. Change the camera and choose **Update…**. Review the affected Reset Camera
   destination and confirm. Undo once. **Opposite** should be unchanged.
5. Choose **Manage › Lock View…**. Confirm that **Update…** and **Rename…**
   are disabled. Save a copy, reopen it and recall both poses. Inspect the
   IDs, locks, current camera settings and reset destination
   with `carto scene view list Guide.bcarto --scene-id "$SCENE_ID"`.

Use **Manage › Restore Original View…** to undo all updates to that view’s
camera, crop and color visibility. The view name stays unchanged. A duplicate
gets its own ID and starts its own reset history at the copied pose.

## Golden and tests

- Golden: [`engine/crates/carto-render/tests/golden/tetons-relief.png`](../../../engine/crates/carto-render/tests/golden/tetons-relief.png),
  800 × 1000, written once with `UPDATE_GOLDEN=1` and looked at; compared by
  `carto_testkit::golden::assert_png` within DSSIM `THRESHOLD` 0.02.
- `cargo test -p carto-session --test tetons_map`: builds the same map through
  `Session` ([`examples/support/tetons_map.rs`](../../../engine/crates/carto-session/examples/support/tetons_map.rs):
  `snapshot_terrain_import` → `prepare` → `commit_terrain_import`,
  `apply_builtin_terrain_preset`, `import_vector` × 3, `set_style_json`,
  `set_label_override`, `move_layer`, `zoom_to_all`, shared map export) and
  compares it with the golden. `cargo run -p carto-session --example tetons_map -- OUT`
  writes the package, PNG and SVG.
- `cargo test -p carto-cli --test tetons_recipe`: runs `recipe.sh` against the
  built binary, checks the receipt (all exit codes 0, layer order, grid) and
  compares the CLI PNG with the same golden, and the SVG's per-layer groups and
  editable labels.
- `python3 -m unittest discover -s scripts/tests` (CI): `test_tetons_fixtures.py`
  checks the manifest, that every committed feature is named, typed and inside the
  AOI, the `derived.json` checksums, and the download/metadata refusal paths. Offline.

Both Rust tests skip and pass, printing `skipped tetons …: run python3
testdata/tetons/fetch.py --fetch tetons-n44w111`, when the DEM window is absent (hosted CI and
fresh worktrees). A skip is not acceptance; [`receipt.json`](receipt.json) is the
record of an actual local run.

### Backend and determinism

The shared export runs terrain with `Backend::Auto`. On the recorded M3 Max it ran
every node on Metal (`metal_nodes` 990, `cpu_nodes` 0 in the receipt's timings), so
the golden is a Metal rendering. There is no switch that forces the CPU terrain
backend for an export, so CPU agreement within 0.02 was **not measured** here (#513); a
Mac without a usable Metal executor skips these Metal-golden comparisons with an explicit message (or fails when `CARTO_REQUIRE_GPU=1`). CPU export/golden parity remains #513. Repeated Metal runs passed against the golden (the
Session test twice, the CLI recipe test once). On this machine the CLI recipe (four
runs) and the Session example wrote byte-identical PNGs (SHA-256 `f5f9f12a…8d51`, in
the receipt); the golden file holds a rendering re-encoded by `carto_testkit`, so its
bytes differ. Byte identity is not the contract; the DSSIM comparison is. Debug-build wall time on the M3 Max: 34–54 s
for the PNG export, about 33 s for the SVG, about 47 s for the Session test and
about 2 min for the CLI recipe test.

Label warnings recorded in the receipt: PNG, 2 of 11 river labels without room; SVG, 5 of 12 river labels and 1 of 10
automatic town labels (Colter Bay Village is pinned and not counted).

### Observed edge effect

The valid relief stops a few hundred metres inside the AOI edges (most visibly at
the north edge, where Jackson Lake's clipped polygon runs a few pixels past the
relief), presumably the Swiss generalization filters' support at the grid edge.
Vectors are clipped to the full AOI. This is a cartographic-review point, not
changed here.

## Owner confirmation — October 14, 2026

- [x] AOI −111.00/43.45/−110.50/43.95, working CRS EPSG:26912, scale 1:100,000,
      30 m grid and 800 × 1000 px output
- [x] Substitute USGS GNIS towns and NHD rivers/lakes for Natural Earth (or choose
      the Natural Earth fallback: one river, no towns)
- [x] Licence and attribution record for USGS 3DEP, GNIS and NHD (U.S. public
      domain) and Natural Earth (public domain)
- [ ] Cartographic sanity of the golden (label choices, Colter Bay Village pin,
      edge effect)
- [x] Network fetch of ~85 MB from USGS for local runs

## Reproduction — October 14, 2026

[`receipt-2026-10-14.json`](receipt-2026-10-14.json) records a new actual run on
**Apple M3 Max**, with Metal device **Apple M3 Max**, using accepted local CI train
`ebd5ecaf1a2b2c14f9123517ad049e7dbba31fd2` (tree
`f78d0533f1086d2ec3ca53bfa7a5a89bd69f1646`). All 17 recipe steps succeeded.
The PNG has **zero differing RGBA pixels** against the retained golden at
800 × 1000; its different file hash is the existing PNG encoding distinction.
Terrain timings report 990 Metal nodes and zero CPU nodes. All 85.0 MB of
USGS sources and the derived DEM window verified against their original pins;
offline vector re-derivation matched `derived.json` byte for byte.

The historic receipt remains unchanged. This reproduction attests the same
golden pixels with measured hardware identity; CPU terrain parity remains
#513, and cartographic/real-agent acceptance remains #47/#50. No 16 GB Mac was
available, so this 64 GB machine does not satisfy #509's 16 GB gate.
