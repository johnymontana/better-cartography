# Compare catalog versions

Select a layer and open **Source → Preview Refresh**. Opening the sheet reads
the map and the local catalog. Check the edition, destination, information
sent and terms. **Compare Versions** authorizes a download for the original
area into a private candidate. Cancel during the download or comparison to
keep the current layer. Closing a finished comparison discards the candidate.

## Reading the comparison

New keyed vector acquisitions store the delivered rows beside the working
table in the document. This costs extra space for the selected data. The
original is the provider result after the area rule. Edits to your working
table leave that original untouched.

- A local change survives when the provider has left that field alone.
  A provider correction also survives when another field on the same row
  was edited locally. Geometry is compared separately.
- If both changed the same field to different values, review the original,
  local and new values under **Resolve fields**. Choose **Local** or
  **Provider** for each conflict. Geometry conflicts show shape fingerprints.
  The comparison blocks Apply above 128 conflicts. Resolve some edits locally
  or add the new version separately.
- Record lists show up to 50 IDs. A formerly unique ID now repeated suggests
  a split. A missing or repeated key cannot establish lineage. Review the
  warning before replacing these rows. Labels without a unique match stay
  on the previous version. Incompatible feature overrides are held for review.
- A proposed rename needs matching column types and at least 90% agreement
  on matched records. Review these proposals, dropped fields and changed
  terms before applying. Broken style or label references block replacement.
- A legacy map may have no original rows. Its edit history is uncertain.
  Choose the whole-row policy after checking which rows would be replaced.
  A successful refresh establishes the new provider baseline.

**Apply** publishes one Undo step. Editing the map or switching the source
after comparison invalidates the review. Save and reopen the map offline to
read the last comparison, decisions, and up to 50 pairs of geometry and
label previews. Geometry text is shortened after 512 characters. The saved
tables retain complete geometries. The current and previous table names are
in the local receipt.

Raster and terrain replacement is disabled in this workflow. Add another
version separately to compare the saved footprints and grids. Unknown grids
remain unverified. Rerunning a derived layer uses existing local inputs and
never requests a source refresh.

## CLI and Local Assistant

The first command below reads the local report and receipt only. The next
two contact the publisher. Apply downloads the current candidate again and
validates it against the review ID printed in the preceding comparison.

```sh
carto catalog refresh map.bcarto "$layer" --inspect
carto catalog refresh map.bcarto "$layer" --json
carto catalog refresh map.bcarto "$layer" --apply --review "$review_id" \
  --decisions '[{"key":"D","column":"population","choice":"take_theirs"}]'
```

Use the actual fields in `preview.analysis.conflicts`. Valid choices are
`keep_mine` and `take_theirs`. Supply `--review` without `--decisions` to
confirm warnings when the comparison has no conflicts.

Ask Local Assistant “Refresh these buildings without losing my edits”.
It reads the saved source and any current staged comparison. It can report
field counts, warnings and blockers without reading cell values or starting
a download. Make the decisions and apply them yourself in Preview Refresh.
