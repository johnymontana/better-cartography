# Fixed thematic classification

Choose one imported vector table with a single unfiltered solid fill, line or marker. Open **Map → Thematic Classification**. Enter a field such as `"areasqkm"` or a repeatable DuckDB scalar expression, choose a method and preview. Apply replaces the template with ordinary style rules and retains the template for recalculation. The source table stays unchanged.

## Checking a native map

1. Import [the six NHD lakes](../testdata/tetons/lakes.geojson), select the layer and open the classifier. Use `areasqkm`, **Manual breaks**, two classes, a single inclusive lower bound of `4`, units `km²` and no denominator.
2. Preview. Expect counts **4 and 2**, zero excluded rows and six observations in the histogram. The higher class includes GNIS identifiers `01590084` and `01604412`. Stop or change an input to discard the review. Apply requires another preview.
3. Apply and check that the two fills differ. Add a frame and legend. Rename the first legend entry by hand. Save, reopen and verify that the label and settings survive. Reverse the ramp and preview. The legend should be listed and zero features should move. Apply, Undo and Redo should preserve the manual text.
4. Edit the source values with the field calculator. The original bounds remain in effect. Preview recalculation to compare the original domain and proposed domain, counts and changed memberships over today's rows. Changing the source expression or normalization suppresses a comparison that would no longer be meaningful. Undo a recalculation to recover the prior classes.
5. Confirm that a locked layer refuses Apply. Unlock and choose **Detach Rules** to keep the ordinary rules for manual editing. Undo restores the binding. A detached multi-rule style needs a new single-symbol template before another classification.

## The same operation through the CLI and local tools

Use the layer ID from `layer.tree.list`. Replace the sample package and ID with the open map's values. The preview returns the review required by Apply. Keep the review unchanged, including its document, revision and fingerprint.

```sh
package=Map.bcarto
layer=00000000-0000-0000-0000-000000000000
carto capability invoke "$package" style.thematic.preview --args - > review.json <<JSON
{"layer_id":"$layer","spec":{"value_sql":"areasqkm","method":"manual","classes":2,"breaks":[4],"units":"km²","low":"#e4f3ef","high":"#09577f","null_color":"#dddddd","invalid_color":"#b14e3c"}}
JSON
jq .result review.json
```

After reviewing the classes, excluded rows and affected legends, run the following command.

```sh
jq -c '{layer_id:.result.review.layer_id,review:.result.review}' review.json |
    carto capability invoke "$package" style.thematic.apply --args -
```

Inspect the saved binding using `style.thematic.get` with a `layer_id`. The `style.thematic.remove_binding` operation takes `layer_id` and the inspected `expected_revision`. The [generated schema](../schemas/thematic.schema.json) describes every field.

## Version 1 behavior and limits

- A numeric cut belongs to the higher class. First and last classes have open tails. Manual and equal-interval classes keep empty bins. Quantiles use nearest ranks, keep ties together and place cuts at the next distinct value. Fisher–Jenks minimizes weighted within-class squared error over distinct values and chooses the earliest final split for exact ties. Automatic cuts coalesce when values repeat. A constant produces one class.
- Categories use exact text in sorted order, with stable text identities. New categories outside a fixed set use the invalid style. Numeric classes have ordinal identities. Negative values remain eligible. SQL nulls, conversion failures, nonfinite numbers and zero divisors are reported separately. Missing inputs take precedence. The histogram has ten equal-width bins, or one for a constant.
- Enter a separate denominator SQL expression for rates, or select density per square kilometre. Density checks each area against the document measurement policy. Use WGS 84 longitude/latitude for ellipsoidal measurement or a suitable projected layer in the declared planar processing CRS. Unsupported transformations and inconsistent measurements fail before publication.
- A preview reads up to 100,000 rows, 24 classes and 128 bytes per category. Exact natural breaks allow 768 distinct values. Density allows 2,048 features and 4,096 vertices per feature. Exceeding a limit refuses the operation without sampling. SQL accepts fields, ordinary arithmetic, casts, conditional expressions and selected scalar functions. Use a field for more elaborate calculations. Window functions, subqueries, volatile functions and aggregates are excluded.
- Fixed breaks and input counts are stored in the document. Reopening, changing scale, moving between atlas pages and editing a field never recalculate them. The original counts describe the last reviewed input. Reclassification and detachment each create one undo step.

## Magnitude circles and linked legends

With a simple point-circle style, turn on **Size circles by magnitude**. Set the reference value, reference length, minimum and maximum in either radius or diameter points. Circle size is the geometric diameter. An outline extends by half its stroke width on each side. The linked legend reserves room for the outline without rescaling the symbol.

| Mapping | Length at a positive normalized value `v` |
|---|---|
| Area proportional, the default | Reference length × √(`v` / reference value) |
| Linear length | Reference length × `v` / reference value |
| Graduated | The length entered for that class |

All lengths use the selected convention. Choose **Clamp** or **Omit** outside the limits. Zero, negative and missing or invalid values each have a separate omission or minimum policy. Choosing minimum requires a positive minimum. The preview records adjusted counts. Omitted samples have a text label and no circle. A sample shown at a limit says so. A cap on any other observed row appears in the review and the legend diagnostics.

The default representative is the highest observed value of each class. To override it, enter one value per resulting class in increasing order, including values for any empty classes. Overrides belong to the saved recipe and remain fixed across refresh. A sample that leaves its class blocks recalculation until corrected. Review warns if a sample lies outside the observed range. Manual legend text and order stay attached to compatible rules. A manual label that differs from the sample value is listed for review in the legend diagnostics.

### Reproduce the editorial size check

1. Import [GNIS towns](../testdata/tetons/towns.geojson). Select the point layer and open **Map → Thematic Classification**. For the synthetic editorial values, enter `CASE gnis_id WHEN '1586909' THEN 0 WHEN '1591745' THEN 2 WHEN '1597064' THEN 4 END`. Use three manual classes with cuts `2, 4`, units `observations` and the same ramp color at both ends.
2. Enable magnitude, choose area and radius, and set a reference of 4 at 6 pt, minimum 1 pt and maximum 12 pt. Leave zero, negative and missing set to omit. Use samples `0, 2, 4` and zero decimal places. Preview should show no mark for zero, then diameters of approximately 8.4853 pt and 12 pt. The other eight rows are missing. Apply.
3. In **Inspect the saved mapping**, check `0, 1, 4, 100, -1, null`. Expect diameters **0, 6, 12, 24, 0, 0** pt. A hundred is capped. The fourfold increase from 1 to 4 doubles diameter. To compare graduated mapping, choose diameter, lengths `3, 6, 9` and the same cuts. Positive values use those discrete diameters.
4. Create a page frame and linked legend. Compare the two drawn samples and the map at two frame scales. At 144 dpi a 12 pt circle spans 24 pixels before its outline. Export SVG, PDF and PNG. Check physical sizes, edit the first visible label and order, reverse the ramp and recalculate. Inspect retained text and any stale-value diagnostics, then Undo, Redo and reopen.

For the same CLI or local tool preview, supply the following optional `size` property inside `spec`. Choose `"mapping":"graduated"` with an additional `"graduated_pt":[3,6,9]` for discrete lengths. The reference is ignored for graduated lengths.

```json
{
  "mapping": "area",
  "measure": "radius",
  "reference_value": 4,
  "reference_pt": 6,
  "minimum_pt": 1,
  "maximum_pt": 12,
  "outside": "clamp",
  "zero": "omit",
  "negative": "omit",
  "missing": "omit",
  "samples": [0, 2, 4],
  "decimals": 0
}
```

After Apply, inspect the saved mapping without changing the document.

```sh
carto capability invoke "$package" style.thematic.query_sizes --args - <<JSON
{"layer_id":"$layer","probe":{"values":[0,1,4,100,-1,null]}}
JSON
```
