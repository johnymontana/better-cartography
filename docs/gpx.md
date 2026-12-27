# GPX for outdoor maps

## Import a local GPX

Choose **File → Inspect and Import Local Data…** and open one GPX. **File → Import Data…** also opens the review when you choose one GPX. Select layers and optional fields. Read and acknowledge the warnings on each selected layer, then choose **Import**. Undo and Redo affect all those layers together.

**The project archives the original file, including unselected locations, personal timestamps and extensions.** Do not use layer selection or Undo to redact a project before sharing. An unreferenced table can remain in the saved database after Undo. To share a subset, export only the intended features and fields to a new GPX and review the file.

| Layer | Representation | Order and metadata |
| --- | --- | --- |
| Waypoints | One point per waypoint | Optional name, elevation and time |
| Routes | One line per route | Original point sequence, route name and optional vertex metadata |
| Tracks | One multipart line per track | One independent line per segment, in file order. No connecting line across gaps |
| Route points and Track points | One point per position | Parent ID, segment and point number, optional name, elevation and time |

The reader recognizes UTF-8 GPX 1.0 and 1.1 with the matching Topografix namespace and a creator. It uses the GPX latitude and longitude attributes to store **X = longitude, Y = latitude** in EPSG:4326 degrees. Longitude runs from −180 inclusive to 180 exclusive and latitude from −90 to 90 inclusive. Elevation is an optional number in metres. Its vertical datum is unknown. Keep it separate from elevations sampled from a DEM. Time is optional RFC 3339 text with a UTC or numeric offset. A missing value stays missing, including between two known values.

The source digest, file name, version, layer and archived bytes identify the snapshot. Within that snapshot, `gpx_id` identifies the original feature (for example `trk:1`) and `gpx_order` is its one-based sequence in the layer. Point tables add `gpx_parent`, `gpx_segment` and `gpx_point`. These are fixed fields. Other fields can be omitted. `gpx_vertices` contains the ordered per-segment names, elevations, timestamps and original XY. Point layers and line layers are independent copies. Editing one does not rewrite the other. A renamed or reordered source is a new snapshot.

Extensions, links, symbols, creator metadata and other unmapped content remain in the archived file. No links are followed. The reader rejects DTDs, custom entities, out-of-range coordinates and unsupported timestamps. Limits include 8 MiB of XML, 350,000 XML nodes, depth 48, 64 attributes per element, 512 namespace declarations, 4,096 bytes per name, 10,000 top-level features and 50,000 positions. A path layer with an empty segment or fewer than two distinct positions in a segment is blocked. You can still select the corresponding point layer where positions exist.

## Export one vector layer

1. Select the vector layer in Layers. Optionally select rows in its attribute table. Choose **File → Export GPX…**. When rows are selected, the sheet defaults to just those rows.
2. Choose **Waypoints** for points, **Routes** for continuous lines or **Tracks** for lines with one or more segments. A route cannot contain separate segments. Polygons, multi-points, mixed families and missing geometry are refused.
3. Choose an optional unique integer order field and text name. Without an order field the export uses ascending table row ID. For waypoints, choose numeric elevation in metres and RFC 3339 text. For line features, keep the vertex field to preserve point metadata. The review refuses stale vertex counts or XY after geometry edits. You can explicitly map geometry Z as metres in place of these elevations. Measures (M), unmapped attributes and map styling are omitted.
4. Choose whether a recorded extension block should stop export or be omitted. Extension content is never copied into the output. Choose **Review** and check counts, operation, omitted fields and warnings. A changed choice invalidates the review. Cancel during review to discard it.
5. Choose **Export…** and a new `.gpx` file outside the document. Review starts from the layer's stored geometry and declared CRS. One checked local horizontal operation converts the selection to WGS84. Unavailable operations or required grids stop the export. There is no vertical transform. GPX 1.1 output is limited to 10,000 features, 50,000 positions, 32 MiB of input geometry and mapped metadata, and 8 MiB of XML. The final staged write cannot be canceled after issue and never replaces an existing destination.

## Repeat with typed tools

Use [local inspection and import](local-intake.md) with the desired GPX layer indices and their suggested field types. The native, command-line and full-agent flows use [the same GPX mapping and report](../schemas/gpx.schema.json). Use the layer UUID from the open package. An omitted row list selects every row. Use `row_ids` for exact physical feature IDs.

```sh
carto capability invoke "$package" data.gpx.describe --args - <<JSON
{"layer_id":"$layer","mapping":{"kind":"track","name":"name","order":"gpx_order",
"vertices":"gpx_vertices","z_metres":false,"extensions":"reject"}}
JSON
```

Read the warnings and keep the report's `review` digest. The export must repeat the same mapping. File-write approval applies to that exact destination.

```sh
carto capability invoke "$package" data.gpx.export --args - <<JSON
{"layer_id":"$layer","mapping":{"kind":"track","name":"name","order":"gpx_order",
"vertices":"gpx_vertices","z_metres":false,"extensions":"reject"},
"review":"$review","path":"$new_absolute_path"}
JSON
```

## Check the result

Open [visitor.gpx](../testdata/m5.5/visitor.gpx), include Tracks and Track points, import, undo, redo, save and reopen. Select Tracks inside the group. Review as a track. Expect one feature, two segments, five positions, four elevations and five timestamps. Switching to Routes should explain the missing segment support. Restore Tracks and export. With GDAL's GPX driver inspect the file independently.

```sh
ogrinfo -al "$new_absolute_path" tracks track_points
```

The first segment has longitudes 0, 0.001 and 0.002. The second has 1 and 1.001. All latitudes are zero. Elevations are 100, 110, missing, 80 and 75 metres. Check that the two lines remain separate. Use [walk.gpx](../testdata/intake/walk.gpx) for all five layers, Unicode, a real zero, a numeric time offset and a blocked extension. Review **Omit** explicitly before export.
