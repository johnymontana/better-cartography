# Prepare Vector Layer

Open **View → Geoprocessing → Prepare Vector Layer**. Choose a local vector table or a reviewed geometry repair and a stable integer or text key. Select all primary features or list exact keys, one per line. A second input always uses the entire layer and its own unique key.

Enter the projected EPSG code for the output. The operation transforms source coordinates in traditional XY order. It uses full double precision unless a decimal grid is selected. A setting of 3 snaps coordinates before and after processing to 0.001 of the projected unit. A coarse grid can remove narrow parts. Collapsed inputs are refused. These are planar operations. Choose a local CRS appropriate for the area.

| Operation | Geometry and attributes |
| --- | --- |
| Extract | Keep the selection and optionally filter by a named field. Equality uses exact text. Ordered comparisons require finite numeric values. Choose null checks explicitly. |
| Merge | Append two layers with the same geometry family, attribute names and types. Attribute order can differ. Separate origin keys disambiguate repeated IDs across inputs. |
| Clip | Intersect each primary feature with the combined polygon mask. Keep primary attributes. Overlapping masks do not duplicate primary rows. |
| Intersect | Output one feature per matching pair with the primary attributes and prefixed secondary attributes. Choose a prefix that keeps names unique. |
| Difference | Subtract the combined polygon mask from each primary feature and retain its attributes. Features missing the mask remain intact. |
| Dissolve | Group on zero to eight attributes. Nulls group together. Keep only the grouping fields and up to sixteen named summaries. Count all rows or non-null fields. Sum, mean, minimum and maximum skip null numeric values. Sum and mean use double precision in stable key order. |

Inputs are homogeneous 2D points, lines or polygons, including multipart features. Overlay masks must be polygons. Invalid or empty inputs require explicit review. Results preserve multipart geometry. Boundary contacts below the primary dimension and empty outputs are omitted. A preview can contain zero rows. Processing is limited to 4,096 features and 100,000 vertices per working table, 100,000 candidate pairs and a conservative 64 MiB paired payload estimate. Names beginning with `bc_` are reserved.

Select **Estimate**, then **Run**. Inspect the output schema and row counts before **Add to Map**. The result stores sorted parent-key arrays as JSON text in `bc_left_ids` and `bc_right_ids`. The stable result key is `bc_id`. For intersection it identifies a pair, for dissolve it identifies a membership set. Reruns of ambiguous lineage with manual edits require a separate output. Save and reopen to inspect the recorded operation or select **Refresh** to check both source snapshots. Choosing **Keep Previous** discards the staged result.

## CLI and agent parity

Use `carto derived estimate` and `carto derived preview` with a process file matching `SpatialProcess` in [the schema](../schemas/derived.schema.json). For an intersection replace the example UUID with the mask layer ID.

```json
{
  "processing_epsg": 3857,
  "decimal_places": 3,
  "operation": {
    "kind": "intersect",
    "other": {"layer": "11111111-2222-4333-8444-555555555555", "key_column": "code"},
    "prefix": "mask_"
  }
}
```

```sh
carto derived estimate Map.bcarto --source parcels --key-column code --name Pairs --process process.json
carto derived preview Map.bcarto --source parcels --key-column code --name Pairs --process process.json --json > review.json
carto derived apply Map.bcarto --report review.json
carto derived list Map.bcarto --json
```

The same object is `request.process` in `data.derived.describe` and `data.derived.preview`. Use the primary UUID in `request.source`, and supply `request.key_column`, `request.name` and optional exact `request.keys`. Submit the complete preview as `report` for approved `data.derived.apply`. The CLI and agent rebuild the deterministic transaction, whereas the native workspace retains it for review.

## Verification

1. Import [geometry-coverage.geojson](../testdata/m5.5/geometry-coverage.geojson) twice, as parcels and masks. In **Prepare Vector Layer** select parcels, key `code`, listed key `a`, EPSG 3857 and full precision. Choose **Intersect with polygons**, masks, key `code`, prefix `mask_`. Run and check two rows, with left key `a` and right keys `a` and `b`. Repeat using the process file above without decimal_places and add `--key a`. Compare fields and parent keys.
2. Discard the preview and confirm both inputs survive. Add the result, undo, redo, save and reopen. Inspect the stored keys and prefix. Edit either source and check **Refresh** marks the result out of date.
3. Run `cargo test -p carto-session derived::spatial_tests` in `engine` on a supported build. The [study-area polygons](../testdata/m5.5/study-areas.csv) each have area 100. The overlap and difference are each 50. The dissolved area is 150. A 10-unit line crossing a 2-unit hole yields two parts totaling 8. The tests cover empty intersections, cancellation, null groups, collision refusal and saved recipes.
