# Check and Repair Geometry

Choose **View → Geoprocessing → Check and Repair Geometry**. Pick an imported vector layer and an integer or text field with a distinct, nonempty value for every feature. **Check Geometry** reads the entire source in its own transaction. The results show source-coordinate bounds and the stable keys of affected features. **Select** puts a feature in the document selection. **Zoom** frames the feature and creates one view edit. Run the check again after a map change. An earlier report's table row IDs are only valid for its original document revision.

Individual checks report invalid rings, holes, collapsed geometry, missing or empty shapes, repeated neighboring vertices and exact coordinate duplicates. An individually valid shape can still overlap another polygon. Enable **Check shared polygon edges** to test polygon pairs for overlap or mismatched shared edges. Set a positive gap width to also flag narrow gaps. Use the layer's coordinate units, including degrees for EPSG:4326. Zero skips gap detection.

The edge test requires individually valid nonempty polygons or multipolygons. It makes no assumptions about the outside boundary. No check certifies complete coverage or network connectivity. The results state whether edge checks ran.

## Repair a copy

Choose all features or list keys. **Use Only This Key** restricts the next repair to one diagnostic's primary feature. Choose **Estimate Repair** and **Preview Repair**. Expand **Feature changes** to review types, piece counts, lower-dimensional pieces and planar measurements. **Discard** keeps the original. **Add to Map** creates a layer in one Undo step.

The saved MakeValid v1 recipe uses DuckDB spatial 1.5.6 and GEOS Linework on invalid 2D lines and polygons. Each input key keeps one output row with all its attributes and all returned parts. A self-intersecting polygon can become a multipolygon. A collinear shape can become linework or a point. The inherited symbol may not draw such pieces. The preview measures line length plus polygon perimeter in source coordinates and area in squared source coordinates. Values for invalid input are descriptive and conservation is not guaranteed.

Valid rows, including repeated coordinates, and empty or missing geometries pass through unchanged. Repair does not infer missing coordinates, remove duplicates, resolve gaps or reconcile coverage. Invalid 3D, measured and unsupported geometry families are refused. A new repair with no invalid feature to repair cannot be applied.

A saved repair tracks the source and selection by key. After a source refresh, **Refresh** marks the previous result out of date. Preview a rerun to see additions, removals and changes. Affected manual edits or incompatible fields block replacement. **Keep Previous** retains the last generation.

Inspection and each selected repair are limited to 4,096 features, 100,000 total vertices and 16,384 vertices per geometry. Shared-edge checks support 128 polygons and 8,192 total vertices. Inspection counts every diagnostic and shows the first 256. A preview with over 256 invalid, missing or empty features is refused so each affected feature is available for review. Extract a smaller set first or select fewer repair keys. The underlying vector workflow also limits input to 100,000 rows, 128 columns and 64 MiB of estimated payload.

## CLI and assistant

With the fixture already imported as a layer named `defects`, run the following commands from the repository root.

```sh
carto derived check Map.bcarto --source defects --key-column code --json
carto derived preview Map.bcarto --source defects --key-column code --name Repaired --repair --json > preview.json
carto derived apply Map.bcarto --report preview.json
carto derived list Map.bcarto --json
carto derived preview Map.bcarto --rerun Repaired --json
```

Supply `--coverage-tolerance 0.1` to check edges and gaps in layer coordinates. Repeat `--key` on a new preview to select keys. The assistant uses `data.geometry.check`, then `data.derived.describe` and `data.derived.preview` with `repair` set to true. Approval of `data.derived.apply` submits the complete reviewed receipt. A changed report or revision requires another preview.

## Native verification

1. Import [geometry-defects.geojson](../testdata/m5.5/geometry-defects.geojson). Open the tool, choose `code`, enable edge checks and run. Expect eight features, four invalid, one missing and eight diagnostics. Edge checks are skipped. Select `bow`, zoom and repeat the check. The feature extent runs from (0, 0) to (2, 2).
2. Estimate the entire repair. Start preview, stop it or discard the result and check the original is still the only layer. Run again. Expect four repairs, two with collapsed pieces and one untouched null. The bow tie becomes two polygon pieces with total planar area 2. Its original computed area was 0.
3. Add the layer. Compare the original and output `code` and `label` columns. Undo and redo, save and reopen. Choose the saved repair. Preview and keep the previous result. Lock the input and verify no repair can be committed.
4. Import [geometry-coverage.geojson](../testdata/m5.5/geometry-coverage.geojson). All four polygons are individually valid. Edge checks with zero tolerance find only the overlap of `a` and `b`. At 0.1 degrees the 0.03-degree gap between `b` and `c` also appears. The matching border of `c` and `d` creates no issue.

The two GeoJSON fixtures are synthetic CC0 inputs authored for #442. The Rust tests in `carto-session/src/derived/tests.rs` freeze these expectations and add an explicitly empty polygon and an unsupported 3D repair.
