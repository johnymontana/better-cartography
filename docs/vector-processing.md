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

## Buffers and measurements

In **Prepare Vector Layer**, choose a source and key, then **Buffer**, **Measure length and area** or **Nearest distance**. Use **Suggest Local CRS** to inspect the UTM zone and sampled scale error for the entire source. Select **Use** to enter its EPSG code or type a different projected code. A suggestion requires one hemisphere and one UTM zone. Preview checks planar work against the selected features, the second layer for nearest distance and the buffer output where applicable. Split polar, global and antimeridian-spanning data. The published extent and sampled 1% maximum scale-error checks limit local distortion but do not guarantee a uniform error over the entire map.

All three operations require full precision and 1–256 primary features. The original horizontal XY geometry drives the result. Changes to map projection, rendering DPI, generalization or visual offsets do not alter the stored measurements. To use a repaired shape, choose the repair layer explicitly. International feet equal 0.3048 metres. US survey feet equal 1200/3937 metres. Area uses square units.

- **Buffer** accepts a fixed radius, numeric field or arithmetic expression using numeric fields, constants, parentheses and `+ - * / %`. The guarded SQL parser restricts the expression to one arithmetic result. A missing, zero, nonfinite or invalid radius stops the whole operation. Maximum magnitude is 100 km. Choose a round, flat or square cap, round, bevel or mitre join, mitre ratio limit of 1–20 and 2–64 segments per quadrant. Flat caps on points give empty output. Enable erosion to use negative polygon radii. Preview lists keys whose entire shape disappeared. Dissolve combines remaining polygons and their parent keys into one feature. Separate buffers retain attributes and `bc_distance`. The arc error shown is the straight-chord approximation in the chosen unit. It excludes projection distortion. Work stops above one million estimated arc vertices or the shared output limits.
- **Measure length and area** adds `bc_length` and `bc_area`. Polygon length includes hole perimeters and its area subtracts holes. Choose planar units in the selected projection or horizontal WGS 84 ellipsoidal measurement. Both store output shapes in the projected CRS. The preview identifies the source revision, content snapshot and method.
- **Nearest distance** compares each primary feature with the full second layer in the chosen projection. A maximum is optional and inclusive. Each row retains the primary attributes and adds `bc_nearest`, `bc_distance` and `bc_ties`. Exact ties choose the first key in text order and record all tied keys in `bc_right_ids`. Unmatched rows have a null distance and nearest key, with zero ties. Preview shows up to 64 samples in key order for all three operations.

The CLI equivalent of **Suggest Local CRS** is `carto derived projection Map.bcarto --source parcels --key-column code --json`. Use `data.projection.describe` with `layer_id` and `key_column` in the agent. Supply the following process file to the estimate and preview commands above or as `request.process` in the agent. Choose a suitable EPSG code for the actual area.

```json
{
  "processing_epsg": 3857,
  "operation": {
    "kind": "buffer",
    "settings": {
      "radius": {"type": "fixed", "value": 10},
      "unit": "metres",
      "cap": "round",
      "join": "round",
      "mitre_limit": 5,
      "segments": 64,
      "dissolve": false,
      "allow_erosion": false
    }
  }
}
```

For a field, use `{"type":"field","field":"width"}`. For arithmetic, use `{"type":"expression","expression":"width / 2"}`. For measurement replace the operation with `{"kind":"measure","method":"ellipsoidal","unit":"feet"}`. For proximity supply `{"kind":"nearest","method":"planar","unit":"metres","maximum":500,"other":{"layer":"11111111-2222-4333-8444-555555555555","key_column":"code"}}` using the second layer UUID.

### Verification

1. Load the two copies of the coverage fixture above. For key `a` choose **Buffer**, select **Suggest Local CRS** and check EPSG 32631. Enter 3857 manually for this equatorial test since the buffer extends across the equator. Use the process settings above, estimate and run. Inspect the 10 m radius, projection warning, output schema and empty count. Add, undo, redo and reopen. Compare the saved settings and parent keys against CLI and agent previews.
2. Try zero and a negative radius without erosion and verify both fail before publication. With erosion enabled, use a radius of −60,000 m on the same square. Expect an empty result and collapsed key `a`. Switch to **Measure length and area** and compare planar and ellipsoidal results. Change display projection and output DPI and rerun the same measurement. Stored values should remain identical.
3. Choose **Nearest distance** with the second copy and a zero maximum. The square touches or overlaps two secondary features including its copy. Check zero distance, key `a`, and two ties. Stop a preview and check the previous layer is intact.
4. Run `cargo test -p carto-session derived::spatial_tests::distance_tests` on a supported build. The point fixture at 10 m and 64 segments per quadrant requires radius error below 10⁻⁸ m, maximum chord error below 0.000754 m and absolute area error below 0.04 m². A 10 m square with a 2 m square hole has 48 m perimeter and 96 m² area. Two targets offset by (3, 4) and (−3, −4) metres tie at 5 m. The 4.99 m limit excludes both.
