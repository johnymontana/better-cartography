# Route elevation profiles

Add a route and a local elevation GeoTIFF to the map, open **Layout**, and add or select a page. With no group selected, choose **Route Profile…** in the Layout inspector.

1. Choose a vector line layer and enter a unique, non-null text or integer field and one exact key value. For imported [GPX](gpx.md) **Tracks** use `gpx_id` and `trk:1` for the first track, or `rte:1` for the first feature in **Routes**. Point layers cannot supply a profile.
2. Choose a DEM band and an interval in metres. Use the band's declared height unit. If absent, supply metres, international feet or US survey feet only when you know the source units. The vertical datum remains unknown. GPX elevations, source Z and timestamps do not supply heights.
3. Choose nearest or bilinear interpolation, a title, metric or imperial labels, chart size and line and fill appearance. Use **Raw ascent and descent** to include those totals.
4. Choose **Preview**. Check the sampled trace, elevation range, distance, missing values and source metadata. **Stop** discards a running preview. Changing any control discards the review. **Add Profile** inserts one editable group 24 points from the top and left. Move it with the selection tool. Undo and Redo cover the whole change.

## From Assistant

Select the route layer, open Layout on the intended page, then use **View → Assistant** and ask “Add a height profile for this route”. After the Assistant reads the bundled guide and checks the layers, choose **Review route profile…**. The native inspector returns to that page. Choose a line and DEM if there are several. Enter the exact field and value yourself. Check the footprint, endpoint heights, sampling warnings and chart label units before approving. A chart must fit at its 24 pt inset. Check any overlap warning and move the group after adding if necessary.

To update an existing profile, select its group in Layout and ask “Refresh a route profile”. An add request creates a new chart even with a group selected. A refresh requires an existing linked group. Missing sources or a changed document require fresh inspection. The model cannot confirm the native edit.

## Measurement policy

The tool transforms the line vertices to WGS84 offline. Distance follows the shortest ellipsoidal geodesic between successive vertices in each part, in stored order. Each part restarts the interval and retains both endpoints. Adjacent parts meet at the same cumulative distance without including a line or distance between them. A regular sample within one micrometre of the final endpoint is merged with that endpoint.

Sampling follows the [point sampling rules](sample-raster.md). The band scale and offset apply before conversion to metres. Bilinear sampling requires all contributing cells. Nodata, unavailable and out-of-bounds positions break the trace and the fill. No smoothing or gap filling is applied. Ascent and descent sum positive and negative differences only between consecutive valid heights within a part. An isolated reading contributes to the height range but has no line or gain. At least two neighboring valid heights are needed. A sampling interval larger than a gap in the actual terrain can miss it. Check the DEM resolution before publishing.

The source must be a local vector table within the extract limits of 100,000 rows and 128 fields. One line or multipart line may contain at most 100,000 vertices, 2,048 parts and 4 MiB of WKB. The interval is 0.1–1,000,000 m with at most 4,096 positions including endpoints. Chart dimensions are 240–4,000 by 118–4,000 points. The chart size and export DPI never determine the sample interval.

## Refresh or detach

Select the **Route profile** group in Items on This Page and choose **Route Profile…** again. Saved values describe the last reviewed samples. A preview reads the current source again. Compare previous and proposed elevation, distance and totals before **Refresh Profile**. Different interpolation, spacing or input data can all change the results. Locked layers and locked target artwork prevent updates. A stale review cannot replace artwork.

The project saves the recipe, source layer IDs, route key, revision, content digests, measured positions, gap reasons and ordinary path and text children. It needs reader 30 while a linked profile is present. If a source goes missing, the saved artwork still displays and exports. Select another valid input to recompute it.

Refresh owns paths, positions and label contents. The group keeps its position and the children retain their identities, compatible appearance edits and text styling. A conflicting paint change, edited path or edited text stops the refresh. Undo the manual edit or choose **Detach & Keep Artwork** to retain the group without its data link. Detachment can be undone. Ungrouping the profile also removes the link. Cross-document paste transfers independent artwork.

## Typed tools and CLI

Use the [request and report schema](../schemas/route-profile.schema.json) with `carto capability invoke`. Set `package`, `page`, `line` and `dem` to the project path, page UUID and layer UUIDs. This example assumes the first GPX track and an elevation band with declared height units.

```sh
carto capability invoke "$package" art.route_profile.preview --args - > review.json <<JSON
{"request":{"page":"$page","at_pt":[24,24],
 "source":{"route":"$line","key_column":"gpx_id","key":"trk:1","dem":"$dem",
           "band":1,"interval_m":50,"interpolation":"nearest"},
 "chart":{"title":"Summit trail","size_pt":[360,168],"units":"metric",
          "show_totals":true,"show_fill":true,"stroke_pt":1.5,
          "stroke_rgb":[28,92,88],"fill_rgb":[188,221,200]}}}
JSON
jq .result review.json
```

After checking the report, send it unchanged. Apply recomputes and verifies the reviewed result before making a single edit.

```sh
jq -c '{report:.result}' review.json |
    carto capability invoke "$package" art.route_profile.apply --args - > linked.json
jq -c '{art_id:.result}' linked.json |
    carto capability invoke "$package" art.route_profile.describe --args - > saved.json
```

Use the saved `.result.request` in a fresh preview for a refresh. It contains the target group and omits a new placement. To detach, pass its group UUID as `art_id` and the current inspected `revision` to `art.route_profile.remove_binding`.

## Native verification

Import [dem-nodata.tif](../testdata/catalog-fixtures/raster/dem-nodata.tif) and this GeoJSON. Choose `code`, `walk`, band 1, nearest, 50 m spacing and metres.

```json
{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"code":"walk"},
"geometry":{"type":"LineString","coordinates":[[10.015,50.075],[10.065,50.075]]}}]}
```

The first height should be 101 m and the length about 3.58 km. Change the title and check that Apply requires another preview. Add the profile and edit the line width in the appearance inspector. Save and reopen. Change the display units and chart dimensions, preview and refresh. Verify identical measured distances, preserved stroke width and editable text in the document. Export SVG and PDF at different output resolutions and check the paths and labels independently. Change the interval, compare the totals, detach, undo and redo. The engine fixture also covers a two-part route with a nodata break, a replacement DEM and three separate trace subpaths. Real mixed-CRS data, independent export readback and cancellation latency on Mac still need qualification.
