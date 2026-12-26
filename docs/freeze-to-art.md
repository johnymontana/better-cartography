# Freeze map layers into artwork

## On the Mac

Add a map frame in Layout. Return to Layers, Control-click the source layer
and choose **Freeze to Artwork…**. Select the destination frame and review
the counts and losses. The default clips the copy to the frame and hides
the original in that frame. Changing either option prepares a new copy.
Cancel stops preparation and discards the review without editing the map.

Choose **Apply** to select the new group in Layout. Expand the layer inside
the group, choose a path and edit a node with the anchor tool. Undo once to
restore the node and again to remove the group and restore frame visibility.

## From the command line

Choose a map frame in an existing package. Use `carto art list` to find its ID.
For a lake layer, prepare a copy and review the report before applying it.

```sh
carto art list map.bcarto
carto freeze prepare map.bcarto --layer lakes --frame "$FRAME" --hide-original --json
carto freeze apply map.bcarto --ticket "$TICKET" --json
```

Substitute the frame ID for `$FRAME` and the report's `ticket` for `$TICKET`.
To discard a preview use `carto freeze cancel --ticket "$TICKET"`. The CLI
stores only the report in a private temporary file. If the document, selection
or rendered contents have changed, prepare again. The typed operations
`art.freeze.preview` and `art.freeze.apply` pass the report directly.

Repeat `--layer` for other names or UUIDs, up to 128 imported vector tables or
managed rasters. Layers retain their draw order. The default keeps the original
visible. `--hide-original` suppresses it in this frame only. The copy uses stored
geometry, layer and frame overrides, and label placement for the selected
layers. It discards marks entirely outside the frame. Crossing marks stay
editable under a rectangular clip unless you pass `--clip false`.

The report counts distinct features with drawn marks, omitted rows, features
whose mark bounds cross the clip and placed labels. Review the losses before
applying. Examples include label halos, group opacity and blend modes. A missing
source or an unsupported conversion blocks apply. Local-only freeze accepts
managed GeoTIFFs, which the engine opens with the GTiff driver. Generic raster
drivers and live services can follow external dependencies and are excluded.

The group appears immediately above the frame. Moving or turning the frame box
also moves this group while the two are siblings. Regroup them separately to
detach the copy. Changes to the frame's extent, scale, projection or map
rotation and later source refreshes leave the copy unchanged. In a session
one Undo restores the artwork tree and the original frame visibility together.

## Package compatibility

Frozen artwork first requires project schema 17. The optional `provenance`
field records the layer, snapshot digest, source key and original frame.
A feature's marks and text share a key. Readers check for provenance at every
group depth. Older packages need no migration. Saving a project with no frozen
artwork uses its previous minimum reader version, including after Undo.
