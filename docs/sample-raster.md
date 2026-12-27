# Sample raster at points

In **View → Geoprocessing → Sample Raster at Points**, choose an imported point layer and a unique non-null text or integer key. Select every point or list exact keys, one per line. Click **Estimate** and **Run** after choosing the local GeoTIFF layer, band, sampling, scaling and field settings.

**Values by key** shows the measurements and every missing reason before publication. **Discard** leaves the map untouched. **Add to Map** creates a vector layer with its own backing table, the original point attributes and three additional fields. It takes one Undo step. The same recipe opens from **Sample Raster at Points…** in the vector data inspector.

The saved recipe records the source key, selection, raster layer ID, raster SHA-256, band metadata, method, output fields and horizontal operation. The source vector snapshot remains independent. **Refresh** checks both inputs. **Replace** reuses the layer ID and preserves the previous generation for Undo. Missing sources, changed inputs during preparation, locks and conflicts with existing manual edits block unsafe replacement. Results remain usable if their source files are unavailable. Documents with sampled point layers require reader version 28.

## Interpreting results

Only stored POINT x/y coordinates are sampled. Presentation overrides never move the measurement. Horizontal reprojection uses one strict offline operation over the raster coverage, with the same resource checks as [Prepare Raster](raster-preparation.md). If required resources are unavailable the operation fails before publication. The engine does not infer a vertical datum or perform a vertical transformation. Existing point Z values, including GPX elevations, have no role in the measurement.

Select a non-alpha band by its one-based index. **Nearest** reads the cell containing the point. Left and upper edges are included, right and lower edges excluded. **Bilinear** interpolates between cell centres and requires every positive-weight contributor to be available and valid. Sampling never substitutes the nearest valid neighbour. Raw values retain the stored band numbers. **Apply scale and offset** returns the interpolated number times the band scale plus its offset. Review source units separately. An unspecified unit means unknown.

With prefix `dem`, the result contains `dem_value` (nullable Double), `dem_valid` (Boolean) and `dem_reason` (nullable text). Valid zero and negative readings stay numeric. Choose **Stop** on name collisions or use **Add a numeric suffix** to pick the first available set, starting with `dem_2_value`, `dem_2_valid` and `dem_2_reason`. Names are checked case-insensitively. Prefixes start with an ASCII letter and accept up to 40 ASCII letters, digits and underscores.

| Missing reason | Meaning |
|---|---|
| `outside_coverage` | The cell or a required interpolation neighbour falls outside the grid. |
| `nodata` | A contributing pixel is invalid, masked, transparent or non-finite in the source. |
| `missing_tile` | A required tile is absent, sparse or unreadable. |
| `transform_failure` | The point cannot be transformed into this grid. |
| `missing_geometry` | There is no coordinate to sample. |
| `non_finite` | Interpolation or scaling produced a non-finite result. |

A run with no valid measurements can be inspected and discarded. It cannot be added as a successful layer. Use 1–4,096 points at a time on a local project table within the existing 100,000 row, 128 field and 64 MiB extract limits. The 128 fields include the three new columns. The raster must satisfy the local GeoTIFF limits for Prepare Raster. Sampling shares its bounded source-window cache, masks and cancellation checks.

## CLI and typed requests

Add `sample` to a [DerivedRequest](../schemas/derived.schema.json) for `data.derived.describe` or `data.derived.preview`. The preview contains `sample.rows` with a key, validity, optional number and optional reason. Send the complete reviewed report to `data.derived.apply`. Use `data.derived.list` for saved recipes and stale state. Sampling is a separate operation from repair and projected vector processing.

Give the same options to the CLI as a JSON file. Substitute the raster layer UUID from your map.

```json
{
  "raster": "00000000-0000-4000-8000-000000000001",
  "band": 1,
  "sampling": "nearest",
  "scaling": "apply",
  "prefix": "dem",
  "collision": "reject"
}
```

```sh
carto derived estimate map.bcarto --source Stations --key-column key_id --sample sample.json --name "Elevation points"
carto derived preview map.bcarto --source Stations --key-column key_id --sample sample.json --name "Elevation points" --json > review.json
carto derived apply map.bcarto --report review.json
carto derived list map.bcarto --json
carto derived preview map.bcarto --rerun "Elevation points" --json
```

## Native verification

1. Import a disposable copy of [dem-nodata.tif](../testdata/catalog-fixtures/raster/dem-nodata.tif). Import the following EPSG:4326 GeoJSON as Stations.

   ```json
   {"type":"FeatureCollection","features":[
     {"type":"Feature","properties":{"key_id":"a"},"geometry":{"type":"Point","coordinates":[10.015,50.075]}},
     {"type":"Feature","properties":{"key_id":"b"},"geometry":{"type":"Point","coordinates":[10.005,50.075]}},
     {"type":"Feature","properties":{"key_id":"c"},"geometry":{"type":"Point","coordinates":[10.25,50.125]}}
   ]}
   ```

2. Select **Sample Raster at Points**. Choose Stations, `key_id`, DEM band 1, nearest, apply scale and offset, prefix `dem`. Verify the preview gives 101 metres for a, nodata for b and outside coverage for c. Check that the two source layers are unchanged.
3. Add the result, check the table and use Undo and Redo. Save, close and reopen. In the saved recipe check the selected band, raster digest and field names. Move the disposable raster away, refresh, then verify that the result stays inspectable and the missing input prevents a rerun.
4. For independent qualification compare a real, mixed-CRS point layer against a separately verified grid and test missing transformation resources. Record the exact Mac, driver, input digest, known sample values, tolerances, memory use and cancellation latency. These checks and local-model equivalence remain open.
