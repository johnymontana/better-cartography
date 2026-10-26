# M4 Data acquisition Preview — 0.5.0

An internal prerelease for people with read access to the private
`johnymontana/better-cartography` repository. Like M3, the app is ad-hoc signed and
**not Apple-notarized**. This is not the production notarized release described by
ADR 0008. The owner's M4 acceptance walk
([#58](https://github.com/johnymontana/better-cartography/issues/58)) is **still open**
at tag time; this prerelease is what that walk and invited testers use.

| Item | Preview |
|---|---|
| Release tag | `v0.5.0-m4` (prerelease) |
| App version / build | `0.5.0` / `5` |
| Supported Mac | Apple silicon, macOS 27 or later; no Intel build |
| Application asset | `Better-Cartography-0.5.0-m4-macos-arm64.zip` |
| Other assets | `SHA256SUMS`, `release-manifest.json` |
| App identity | Better Cartography / `com.bettercartography.app`, unchanged |

## Download and install

Sign in to GitHub with repository read access and open
[the M4 preview release](https://github.com/johnymontana/better-cartography/releases/tag/v0.5.0-m4).
Download the application ZIP and `SHA256SUMS` under Assets into one folder. GitHub's
Source code archives contain source, not the Mac app. With authenticated GitHub CLI:

```sh
gh release download v0.5.0-m4 \
  --repo johnymontana/better-cartography \
  --pattern 'Better-Cartography-0.5.0-m4-macos-arm64.zip' \
  --pattern SHA256SUMS --pattern release-manifest.json \
  --dir ./m4-preview
cd m4-preview
shasum -a 256 -c SHA256SUMS
```

Require `OK` for the ZIP. Supply `GH_TOKEN` securely if you use a token; never put it in
URLs, files, arguments or shell history. The checksum checks the bytes against the
release record, not an Apple signature or notarization.

Quit an older preview, extract the ZIP in Finder, move **Better Cartography.app** into
Applications and open it. If macOS blocks the unnotarized app, use **System Settings →
Privacy & Security → Open Anyway** after the first attempt, as in
[Apple's per-app instructions](https://support.apple.com/guide/mac-help/open-a-mac-app-from-an-unknown-developer-mh40616/mac).
Do not disable Gatekeeper or strip quarantine recursively; report a checksum mismatch or
damaged-app message instead. Managed Macs may need an administrator. The ZIP bundles its
native libraries, projection resources, terrain shaders, the DuckDB spatial and httpfs
extensions and dependency notices; it needs neither Homebrew nor Xcode. No model weights
or updater are included. Production signing remains #71/#72/#73.

## Find, add and keep data

The catalog (View › Catalog ⇧⌘D, the **Add Data** toolbar button, or the sidebar's
Layers | Catalog switch) searches descriptors bundled with the app. Searching, describing,
comparing and planning send nothing; only **Add to Map**, Find Scenes…, Find Products,
Connect a Service… and place search use the network, and each says where it sends.

1. **Discover (CAT-01).** With Wi-Fi off, open a map and the catalog. Search `buildings`,
   then `sentinel`. Each row shows provider, geometry, licence (unknown stays unknown),
   the estimate for your area and why it matched. Type a sentence such as
   `huts, viewpoints and water sources along the route` and press Return: editable
   **Understood as** chips appear (Keywords, or On this Mac with a local model); remove
   one and the results change. ⌘K `Find rivers` opens the catalog with that query.
2. **Compare (CAT-01).** Elevation › Copernicus DEM GLO-30 › **Add to Comparison**, then
   AWS Terrain Tiles › Add to Comparison › **Compare 2 Sources**. The sheet ends with
   "Nothing was requested."; a fourth source is refused ("Compare up to three sources").
3. **Choose the area (CAT-02).** Bottom bar **Area**: Map extent, Current view,
   **Place…** (type `Jackson` ↵; sends only the name to Apple Maps; offline it reads
   "Place search unavailable offline"), **Route corridor…** around a selected line,
   a selected polygon, or **Typed bounds…**. The coverage preview outlines the area;
   bounds across 180° block Add with the reason. View › Go to Place… (⇧⌘G) frames a
   place as one Undo step.
4. **Read the plan (CAT-03).** Select a dataset: the inspector shows Area, Network
   (destination and what is sent), Credentials, Estimates and Usage. Overture Land
   Cover shows "licence to check" and Add stays disabled (CAT-03A).
5. **Acquire (CAT-04, CAT-05).** Wi-Fi on. Natural Earth › **Admin 0 Countries
   (1:110m)** › **Add to Map**. The job card and toolbar pill step through the stages
   with byte progress and a Cancel control; Cancel adds nothing. The result is one
   layer; **Edit › Undo "Add …"** removes it in one step. Repeat with Overture Places
   on a city view and Copernicus GLO-30 on a small area (about 42 MB per 1° tile).
6. **Keep (CAT-06).** Select the layer: the inspector's **Source** section shows
   provider, dataset, release, requested and delivered area, licence, attribution and
   retrieval date, with **Copy Attribution**; the sidebar's **Sources** list and a
   download badge mark it. **Prepare Offline** pins the source files (one Undo step).
   Save, quit, turn Wi-Fi off and reopen: the layer draws and Source still reads
   Ready. **Preview Refresh…** fetches the same request again and lists added, removed
   and changed features with **Keep my edits** selected; Refresh is one Undo step.
7. **Basemap recipe.** Frame the Tetons (about −110.85, 43.65 to −110.65, 43.85,
   EPSG:4326), then Catalog › **Suggested for This Map** › **Add Basemap**: Copernicus
   relief, Natural Earth countries and Overture roads, paths, buildings and places
   arrive as one layer group and one Undo step. Missing roles are listed, not hidden.
8. **Assistant parity (CAT-07).** With a local model chosen in Models…, ask the
   Assistant (or ⌘K) `Get trails and huts for this valley`. A **Catalog plan · Not
   downloaded** card names the datasets and the words it could not cover;
   **Open in Catalog** opens the same chips, area and plan. Nothing downloads until you
   choose Add to Map. From a source build, `carto catalog plan <map> <dataset>` and
   `carto catalog propose` print the same plan; the ZIP does not include the CLI.
9. **Services and imagery.** **Connect a Service…** takes a WFS 2.0 / OGC API Features,
   WMS / WMTS or STAC URL (for example
   `https://demo.pygeoapi.io/master/collections/lakes`). A service dataset needs
   **Record Licence…** before Add. For Sentinel-2 (Open Data › Imagery), **Find
   Scenes…**, tick a scene, then Add composites a true-colour raster for the area.
10. **Tiles.** File › Add Tile Layer… (MVT or PMTiles): cached tiles keep drawing while
    the rest arrive. View › Attribute Table (⌥⌘T) browses the cached rows read-only,
    with a banner saying how many of the view's tiles are cached.

Use the **Assistant** as in M3 for map edits; check the **Engine result**, not the prose.

## Scope and limits

**Works end to end in this build:** Natural Earth (1:10m and 1:110m countries, places,
rivers; 1:110m lakes), Overture Places, Buildings and Transportation (release
2026-09-23.1), Copernicus DEM GLO-30, AWS Terrain Tiles (z13 in the app), USGS 3DEP
1 arc-second (and the pinned Tetons benchmark), WFS 2.0 / OGC API Features, WMS
1.1.1/1.3.0 and WMTS 1.0.0, STAC with Earth Search Sentinel-2 L2A as the imagery proof,
PMTiles and XYZ/MVT vector tiles with the read-only tile attribute table, Prepare
Offline, Preview Refresh, the Tetons basemap recipe, place search, route corridor /
polygon / typed-bounds areas, Compare Sources, plain-language search, assistant catalog
plans, API-key connections in the Keychain, and terrain DEM replace/relink/offline (#318).

**Listed but unavailable or deferred:**
- Landsat Collection 2 Level-2 is listed as "Not addable": its bands are requester-pays
  (#834, M8).
- USGS 3DEP 1/3 arc-second and 1 m are blocked by the 256 MiB acquisition cap (cells of
  about 400 MB and 240 MB).
- swisstopo #355, OpenTopography #356 and GEBCO #357 moved to
  [M8 Catalog v2](https://github.com/johnymontana/better-cartography/milestone/16).
  OSM, TIGER, HydroSHEDS, GBIF, ArcGIS and PostGIS adapters are Post-1.0.
- Benchmarks, named hardware and the live fault sweep are #363 (M6). The 16 GB
  qualification (#509) is unmet; Full Agent acceptance #50 is open.

## Known limitations

- **No live provider qualification.** Tests use loopback fixtures; real Natural Earth,
  Overture, Copernicus, AWS, USGS, Earth Search, WMS/WMTS and public tile hosts were
  smoke-tested at most once, and on-screen checks beside the design boards are pending.
- **Assistant and chips:** no claim about real-model quality or latency. The catalog
  proposal and "On this Mac" chips were tested with stub models only.
- **Overture Buildings** over a large area can exceed the 256 MiB cap and add nothing;
  Overture footers are read before that cap is checked. Overture files cannot be pinned
  offline (no published digest; shown as `no_digest`).
- **Copernicus** downloads whole ~42 MB tiles rather than the area's window; a
  mostly-ocean area can plan and then fail late. Download size shows as unknown.
- **AWS Terrain Tiles** has no zoom picker in the app (CLI `--zoom` only); a plan wider
  than 180° of longitude fails after downloading.
- **Refresh** cannot tell your edits from provider changes (every changed feature is a
  candidate edit, so Keep my edits also keeps provider updates out); vector layers only.
  Service (WFS/OGC) layers need Connect a Service… again after a relaunch first.
- **Connections:** an expired key cannot be replaced in the app, although the message
  names a "Catalog > Connections" screen that does not exist.
- **WFS/OGC:** a described column that never appears in the area refuses the add;
  http-only legacy services are refused; authenticated services are out of scope.
- **WMS/WMTS:** with partial results kept, an all-missing result is still added as a
  transparent "Partial" layer. Describing the Earth Search root hides the bundled
  Landsat entry.
- **Tiles:** tile layers cannot be materialized into editable features or pinned
  offline; the coverage preview can fetch uncached tiles of your own tile layers.
- **Cancel** acknowledged at the last moment can still publish the layer; slow small
  downloads show 0 bytes until done (progress moves per 256 KiB).
- M3 limits carry over: [#682](https://github.com/johnymontana/better-cartography/issues/682)
  model quality, [#683](https://github.com/johnymontana/better-cartography/issues/683)
  cross-process cancel, canvas performance #286, and the
  [M2 moving-map guidance](https://github.com/johnymontana/better-cartography/blob/v0.3.0-m3/docs/releases/m2-preview.md).
  Report findings on [triage #731](https://github.com/johnymontana/better-cartography/issues/731).

## Build and package

From clean committed source on Apple silicon with Xcode 27 and build prerequisites:

```sh
scripts/build-preview.sh
python3 scripts/package-preview.py --version 0.5.0-m4 --readme docs/releases/m4-preview.md --output dist/0.5.0-m4
```

The build record binds the optimized arm64 app to source, executable, Cargo lock, Swift
pins and toolchain. Packaging stages a copy, bundles the native runtime and notices,
signs ad hoc, audits every Mach-O and load path, re-extracts the ZIP and checks its
signature. Outputs are the application ZIP, `SHA256SUMS` and `release-manifest.json`.
Use a new output directory per attempt. The app version must read 0.5.0 for this
command; Beta 0.5 packaging (`scripts/package-beta.py`) expects 0.5.0 build 5 and is a
separate, later step.
