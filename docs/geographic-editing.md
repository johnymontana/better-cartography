# Editable geographic layers

Select an imported vector layer and choose **Map → Geographic Features…**. Pick a stable text or integer key and enter a name for the new copy. **Preview** checks the complete source. **Apply** creates a separate editable layer, selects it and leaves the acquired snapshot unchanged. A service needs to be materialized locally first. There is no provider write-back.

Coordinates always use the displayed source CRS, in X, Y order. For example, in EPSG:4326 enter longitude first, in degrees. Page points, view pixels and representation displacements cannot address these commands. A geographic edit changes the copy's data. Existing label overrides and representation artwork remain on the original when forking. A later edit touching a feature with a manual label or representation override on the copy is refused for review.

## Commands and identity

Each Apply publishes a private, indexed generation in a single document history step. Stop, an input change, dismissal or a stale preview discards the candidate. Undo restores the previous generation. Redo restores the same identities. The project needs reader 27 only while a local fork is present. The first generation remains the comparison base across save and reopen.

| Action | Preconditions and result |
| --- | --- |
| Create | Use the layer's geometry family. Supply field values or leave them null. The new UUID has no provider parent. |
| Set attributes | Check the fields to change. Type their canonical text, such as `12` for an integer, or select Null. Unchecked fields are retained. Unknown fields and silent coercion are refused. |
| Move, add or remove vertex | Part, ring and vertex indexes start at zero. A point has vertex zero. Add inserts after the named line or ring vertex. Moving or removing the first vertex also updates ring closure. |
| Split | Pick an interior vertex of a single line. Both children include that vertex, inherit all attributes and receive distinct UUIDs with a common parent. |
| Merge | Pick two features of one geometry family. Review and set every differing attribute, including explicit nulls. Equal fields carry through. GEOS unions polygons or points and joins connected linework where possible. A disjoint result may be multipart. One new UUID records both parents. |
| Add or remove ring | Enter a closed XY coordinate array for an interior ring. Ring zero is the exterior and cannot be removed. |
| Add or remove part | Add one simple geometry of the same family. Remove an indexed member of a multipart geometry. Use Delete for the final part. |
| Delete | Remove one UUID. A later feature with the same ordinary attributes receives a fresh identity. |

Three ordinary exportable columns carry identity. `bc_feature_id` is the local UUID, `bc_parents` records immediate parent UUIDs and `bc_sources` records all original source keys, including across repeated splits or merges. Both lists are JSON text. The render ID is derived from the UUID, independent of table order. The editable inspector reports that mapping. Original key attributes remain ordinary attributes and cannot transfer ownership. Use these lineage fields in GIS exports. Ordinary style and export paths read the currently published generation.

An editable copy accepts one family of valid, simple, nonempty XY features. Review repair separately for invalid geometry. Both Z and M are refused at fork. There is no implicit flattening or interpolation. The source needs at most 61 fields including geometry, at most 2,048 features and a bounded 4 MiB snapshot. Three identity columns bring the local maximum to 64. Binary attributes and generated source IDs as keys are unsupported. Line and polygon vertices must be finite with distinct consecutive vertices. Paths require at least two positions and closed rings at least four. Individual geometry validation does not check shared coverage. The single-feature commands move only the named feature.

## Incoming sources

After the original layer refreshes, reload the geographic inspector on the copy. **Coordinates, attributes, lineage and source comparison** lists the current local rows and differences from the retained base. A source-key match locates candidates for comparison. Geometry and every attribute are compared. An incoming addition, removal, change, identical concurrent change or conflict is reported separately. A split or merge maps each original key to all local descendants. When the same key changed on both sides, inspect the base record, local IDs and incoming record together. Missing sources, invalid incoming geometry, duplicate keys, schema changes and CRS changes report an unavailable comparison and preserve the local rows. This operation never resolves a conflict automatically.

## Native verification

1. Import [GNIS towns](../testdata/tetons/towns.geojson). Open the geographic inspector and choose `gnis_id`. Preview a fork. Use Stop during a second preview, then preview again and Apply. Verify the selected copy has eleven features and a distinct layer ID. The original file and imported table are unchanged.
2. Use **Create** at `-110.75`, `43.8`. Choose an available text field, set it and review the new ID before Apply. Move that point to `-110.74`, `43.81`. Verify the same ID, Undo, Redo and reopen a saved package. Try Delete, then Undo and verify the restored ID. Lock the layer and verify a preview cannot publish.
3. On a small XY line layer create a route with `[[0,0],[2,2]]`. Insert `[1,1]` after vertex zero, move vertex one and split at vertex one. Verify the two children inherit attributes and point to the original UUID. In the source layer modify an attribute of a separately edited feature. Reload the local inspector and compare all three records.
4. On an XY polygon layer create adjacent squares `[[[0,0],[5,0],[5,5],[0,5],[0,0]]]` and `[[[5,0],[10,0],[10,5],[5,5],[5,0]]]`. Set distinct names. Verify Merge refuses an unresolved difference, then choose a name and apply. Inspect both parent IDs. Add the hole `[[1,1],[1,2],[2,2],[2,1],[1,1]]`, remove ring one and add a disjoint square as another part. Remove part one. A hole outside the exterior must fail without a revision change.
5. Save and reopen the document. Export the copy to a GIS format with full field names and inspect geometry, scalar fields and the three lineage columns independently. Check the source file against its original hash. Repeat with a Z or M source and verify that creating a fork is refused.

## CLI and local assistant

The [typed schema](../schemas/editable.schema.json) defines the complete request, review and result formats. Start with `layer.tree.list`, `data.layer.describe` and `document.info.describe` for the real layer UUID, field names and current revision. A suggestion ends at Preview. To apply, pass only the unchanged review on the same layer. An agent uses the same operations and honors locks, approvals, conflicts and explicit choices.

```sh
jq -n --arg layer "$source" --argjson rev "$revision" \
    '{layer_id:$layer,request:{expected_revision:$rev,edit:{action:"fork",name:"Town corrections",key_column:"gnis_id"}}}' |
  carto capability invoke "$package" data.editable.preview --args - > fork.json
jq '.result' fork.json
```

After review, obtain the stable copy ID and inspect the features.

```sh
jq -c '{layer_id:.result.review.layer_id,review:.result.review}' fork.json |
  carto capability invoke "$package" data.editable.apply --args - > accepted.json
jq -c '{layer_id:.result.layer_id}' accepted.json |
  carto capability invoke "$package" data.editable.get --args - > copy.json
```

For a point correction, use a reviewed UUID from that inspection.

```sh
jq -c --arg id "$feature" '{layer_id:.result.layer_id,request:{expected_revision:.result.revision,edit:{action:"move_vertex",id:$id,at:{part:0,ring:0,index:0},position:[-110.74,43.81]}}}' copy.json |
  carto capability invoke "$package" data.editable.preview --args - > correction.json
```

The Rust tests use small generated GeoJSON sources for exact identities, conflicts, ring edits, union and split checks. Native, independent GIS and local-model verification require separate evidence on supported hardware.
