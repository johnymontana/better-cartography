# Polygon scale representations

Use **Map → Scale Representations…** on a local, imported polygon layer. One source can have up to 16 named variants. The layer keeps its identity, styles, ordinary attributes, selection, manual label IDs and original geometry. A variant supplies drawing geometry through the existing scale-dependent join. Canvas and graphic exports such as SVG and PDF use that same scene. Geographic data exports continue to read the original coordinates.

## Design a range

1. Choose a unique text or integer field such as `area_id`. Auto-assigned IDs and physical row positions are unsuitable as keys. Give the variant a name. Applying with that same name replaces it after review.
2. Enter the low, target and high scale denominators. At 1∶10,000 enter 10000. Enabled ranges include both endpoints and cannot overlap. The target must be inside its range.
3. Choose **Projected ground metres** or **Paper millimetres at target scale**. For example, 0.3 mm at 1∶10,000 gives 3 m on the projected grid. That same geometry is used throughout the range. Projection distortion still applies. Geometry is prepared in the layer’s source coordinates using the EPSG linear unit conversion.
4. Add protected keys, one per line, to keep those features and all their shared borders fixed. Enter a positive gap check width in metres to reject narrow gaps. Zero checks edge agreement and overlaps without classifying separated polygons by distance.
5. Preview the original solid boundaries and dashed candidates. Review the changed row count, vertex counts including closure, converted tolerance and warnings. Stop or Discard leaves existing variants intact. Apply creates one history step. Select a saved name to load and preview its settings again.

Clear **Display this geometry inside its scale range** and apply to disable a variant. The layer style’s generalization setting also controls all its variants. A layer with named variants draws original geometry outside their enabled ranges or when the chosen variant is stale. Ordinary layers without named variants continue to use the existing per-feature scale buckets. That per-feature algorithm can change shared edges independently.

## Coverage contract

The pinned DuckDB 1.5.6 spatial interface exposes GEOS `ST_CoverageInvalidEdges`, `ST_CoverageSimplify` and `ST_CoverageUnion`. The algorithm recorded as `duckdb156_geos_interior_v1` sorts by stable key, removes protected rows from the simplification input and passes `false` for boundary simplification. This preserves exposed perimeters including holes and the edges of protected neighbors. GEOS uses effective triangle area to simplify shared chains. The following checks constrain the result beyond the algorithm’s own tolerance semantics.

- Use simple, valid, nonempty XY polygons or multipolygons in a projected EPSG CRS. Split antimeridian crossings and reproject appropriately before import. Geographic degrees, unsupported units, Z and M, invalid inputs and generated layers are refused. Limits are 2,048 rows, 64 fields, 4 MiB of snapshot data and 65,536 coordinates. The same bounded snapshot reader as geographic editing excludes binary attributes and reserved local identity fields.
- Check the entire coverage before and after, including protected features. Require matching edges, no overlaps and an unchanged topological union. This preserves exterior boundaries and excludes new gaps. With a positive gap threshold both checks include narrow gaps. A valid coverage can already contain intentional holes.
- Retain every row and each polygon’s part and ring counts. Require more than half of each corresponding old and new area in common. Both boundaries must fall inside the other boundary’s tolerance buffer. Refuse ambiguous matches, collapse, lost holes or islands, invalid geometry and displacement outside the bound. Reduce tolerance or protect a feature to preserve small details.
- Save settings, source and result fingerprints, algorithm and the indexed geometry generation in the package. A layer with variants requires reader 29. A source key, row identity, geometry, projection or output mismatch stops use of the entire affected variant. Original data remain available. In the inspector, reload, select a stale name, preview and review before replacing it. Resolve manual labels and representation overrides first if feature correspondence is uncertain. A compatible attribute-only update uses live source attributes.

Road thinning, divided-road merging, displacement and feature aggregation are outside this operation. Manual symbol displacement and path adjustments stay separate.

## Verification on a Mac

1. Load [the frozen seam](../testdata/m5.5/shared-seam.csv) as WKT in EPSG:3857, using `area_id`. The [multiscale fixture](../testdata/m5.5/manifest.json) assigns this projected CRS to the supplied numbers. Enable layer generalization. Save **Detail** at denominators 1 through 4,999, target 100, paper tolerance 0.3 mm. Expect 18 vertices including closures. Save **Overview** at 5,000 through 20,000, target 10,000, also 0.3 mm. Expect 10 vertices and two changed polygons.
2. Compare the canvas, SVG and PDF at both target scales. For a 720-point-wide map, use an extent 25.4 m wide for Detail and 2,540 m wide for Overview, centered on (10, 5). The original has six shared vertices. Overview must have the same straight shared edge in opposite directions from (10, 0) to (10, 10). Its greatest offset from the original is 1 m. Each polygon still has 100 m² area, the union 200 m² and the overlap zero.
3. Protect `west` and preview Overview again. Expect both boundaries unchanged. Discard, then try overlapping ranges, a missing protected key, a locked layer, Stop and a stale preview. Confirm no replacement. Verify Undo and Redo restore the original variant and review state. Save, reopen and verify the same scale choices. With VoiceOver, use Tab through the named settings, type the values and activate Preview and Apply using Space.
4. Export geographic data. Reopen it independently in a GIS and check the original sawtooth, attributes, IDs and areas. Change a source polygon, reload the inspector, and verify a stale warning, original rendering and the review path. Try a layer in degrees and an overlapping coverage to verify refusal.
5. The session test adds a hole, detached island and a narrow 0.2 m exterior corridor to the two-row fixture. Repeat that case with a 3 m ground tolerance. The exterior, hole and island must survive, both rows remain, and the output has 28 vertices including closures.

## CLI and local assistant

The [typed schema](../schemas/coverage.schema.json) is shared by the inspector, CLI and local assistant. Inspect the layer using `data.coverage.get` and its fields with `data.layer.describe`. Preview a change using the source UUID and revision from inspection.

```sh
jq -n --arg id "$layer" '{layer_id:$id}' |
  carto capability invoke "$package" data.coverage.get --args - > variants.json
jq -c '{layer_id:.result.layer_id, request:{expected_revision:.result.revision,
  settings:{name:"Overview",key_column:"area_id",min_scale:5000,target_scale:10000,
  max_scale:20000,tolerance:0.3,unit:"paper_millimetres",gap_metres:0,
  protected_keys:[],enabled:true}}}' variants.json |
  carto capability invoke "$package" data.coverage.preview --args - > variant-preview.json
jq '.result | {counts,ground_metres,warnings,before,after}' variant-preview.json
```

After reviewing the candidate, submit the unchanged receipt for this document and layer.

```sh
jq -c '{layer_id:.result.review.layer_id,review:.result.review}' variant-preview.json |
  carto capability invoke "$package" data.coverage.apply --args -
```
