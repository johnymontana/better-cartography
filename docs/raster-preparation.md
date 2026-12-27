# Prepare a local GeoTIFF

Select a local raster layer, then choose **Prepare…** in the Raster inspector. The sheet starts with the source grid. Use **Estimate** to check the target edges and storage budget, then **Prepare Preview**. Review the actual valid pixel count, output ranges, rounding and metadata warnings. **Add Layer** adopts the staged GeoTIFF in one Undo step. Closing the sheet, **Stop** and **Discard** leave the map unchanged.

A saved result contains its own immutable GeoTIFF, the input grid and band metadata, SHA-256 identities for both files, and a versioned recipe. **Refresh** checks the original source again, using a streaming digest. If that input changes or disappears the previous result remains usable. **Reuse settings** loads the original source, grid, mask and band choices. Each new run adds a separate result so existing styles and manual work stay intact. A document with any prepared result requires reader version 26.

For values at a set of known positions, use [Sample Raster at Points](sample-raster.md).

## Grid and pixel rules

- Choose one to four distinct data bands in output order. Numbering starts at one. Input must be a single local, regular, north-up GeoTIFF with 1–64 numeric bands, a static 2D EPSG CRS, finite scale and offset and self-contained georeferencing. Palette, complex and 64-bit integer bands, external masks, auxiliary metadata, external overviews and multiple alpha bands are unsupported.
- In target GIS x/y coordinates, the origin is the outer upper-left edge. Both pixel sizes are positive. The right edge is west plus columns times pixel width. The bottom edge is north minus rows times pixel height. Changing the target EPSG requires entering the target grid in its units. For reprojection the worker resolves one strict operation over the full target extent and uses the pinned pipeline and grid resources for all tiles. Unavailable resources or an unsupported transformation stop preparation.
- An optional polygon has 3–256 vertices, one comma-separated x,y pair per line in target coordinates. Supply one simple ring without a repeated closing vertex, holes or collinear edges. The mask tests pixel centres with a half-open even–odd rule. Outside the mask or source, pixels receive the output nodata sentinel.
- Categorical data uses nearest sampling and retains raw codes. For continuous data choose nearest or bilinear explicitly. Bilinear uses pixel centres and renormalizes the valid neighbours. Every selected band must be valid at each contributing source cell. A non-finite value, declared nodata, zero validity mask or nonpositive alpha excludes the cell. Positive alpha is binary validity. Display transparency has no effect.
- Preserve the original scale and offset tags or apply them to the interpolated values and store identity scaling. Units are retained. Choose uint8, int16, float32 or float64. Integer rounding uses nearest with ties away from zero. Category changes, overflow, a nonrepresentable nodata value or a collision between valid data and the output sentinel block the result. An optional internal mask records shared validity. Output is numeric. Palette, styling, colour interpretation, descriptions and statistics are outside the copied metadata.
- Preparation uses one serial tile worker with 128 × 128 output tiles, up to eight cached source windows and a 32 MiB working reservation under the terrain resource controller. GDAL maintains its own process cache. Source files are capped at 8 GiB, estimated source blocks at 16 MiB and each output dimension at 65,536. The estimated tiled file must fit 96 MiB. Allow space for staging and adoption plus a copy when saving the project. The estimate does not reserve disk space.

## Delivery and typed tools

Open **Prepare…** on any raster and use **Saved preparations → Export GeoTIFF…**. Choose a new .tif or .tiff outside the package. The engine verifies the managed bytes against the reviewed hash and publishes through the shared staged file writer. It refuses existing outputs and conflicting auxiliary files. The result is a tiled, Deflate-compressed GeoTIFF. No COG conformance is claimed.

The [typed schema](../schemas/raster-preparation.schema.json) defines the request, estimate, report and saved status. Use the source UUID from the layer list. A complete request for the fixture below looks like this after substituting the UUID.

```json
{
  "source": "00000000-0000-4000-8000-000000000001",
  "name": "Survey crop",
  "bands": [1],
  "target_epsg": 4326,
  "origin": [10, 50.08],
  "resolution": [0.01, 0.01],
  "size": [8, 8],
  "polygon": null,
  "categorical": false,
  "resampling": "nearest",
  "datatype": "float32",
  "scaling": "preserve",
  "nodata": -9999,
  "write_mask": true
}
```

| CLI | Typed capability |
|---|---|
| `carto raster-prepare info map.bcarto Source` | `data.raster.get` |
| `carto raster-prepare estimate map.bcarto --request request.json` | `data.raster.describe` |
| `carto raster-prepare preview map.bcarto --request request.json > report.json` | `data.raster.preview` |
| `carto raster-prepare apply map.bcarto --report report.json` | `data.raster.apply` |
| `carto raster-prepare list map.bcarto` | `data.raster.list` |
| `carto raster-prepare export map.bcarto "Survey crop" --path survey.tif` | `data.raster.export` |

CLI and typed apply rebuild and compare the complete preview before committing. An edited receipt or changed source, document revision or lock requires a new review. File export requires its own destination approval. Ctrl-C interrupts CLI preview, list or apply. The agent operations return synchronously and share the active run’s stop signal.

## Native verification

1. Make a disposable copy of [dem-nodata.tif](../testdata/catalog-fixtures/raster/dem-nodata.tif). Add it to a blank map. Select its Raster inspector, choose **Prepare…**, keep the native grid and select nearest. Verify an 8 × 8 EPSG:4326 grid with a 0.01° pixel size, left edge 10 and top edge 50.08. Estimate, preview and check 60 valid values in the range 101–176 metres.
2. Discard. Enter 101 for output nodata and verify preview refuses a collision without adding a layer. Restore −9999. Prepare and add, then Undo and Redo. Save As and reopen. Refresh the saved preparation, then remove the disposable source and refresh again. Verify the stale result remains renderable and exportable.
3. Export a new GeoTIFF. Independently inspect bounds [10, 50, 10.08, 50.08], unit, nodata, mask and cell values against the [fixture record](../testdata/catalog-fixtures/manifest.json). Confirm an existing output cannot be replaced.
4. On a valid local source, repeat at higher resolution, press Stop during tiling, and check that the previous output and history are unchanged. Qualify memory, throughput, cancellation latency and disk exhaustion on the actual Mac. Also exercise mixed CRS, missing grid resources and a third-party TIFF reader on the intended deployment build. These hardware, independent-reader and real-datum checks remain open.
