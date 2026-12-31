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

## From a joined table to a linked key

The following exercise uses [the towns layer](../testdata/tetons/towns.geojson) and [the editorial CSV](../testdata/m5.5/editorial.csv). The observations are fictional. The original CSV deliberately contains two conflicting rows for the same town.

1. Select the imported towns. Choose **Show Attribute Table → Join Table…**, use `gnis_id` for both keys and select `numerator` and `denominator`. Confirm the duplicate key is refused. For this exercise make a separate CSV copy containing the header and the first **five** rows of data, ending with `1603585,3,0`. Keep the original fixture intact. Join the copy with no prefix. Five towns match and six are unmatched.
2. Open **Map → Thematic Classification**. Use **Start from Preset → Proportional population**, choose **numerator** and **Use in Draft**. Pick **denominator** in the denominator field menu. Use three manual classes with cuts `0.2, 0.4`, units `ratio`, a reference of 0.4 at a 6 pt radius and the Tidewater palette. Choose separate null and invalid colors. The text below each field picker accepts an advanced expression.
3. With Keyboard navigation enabled in System Settings, use Tab and Shift-Tab through fields, Space to open menus, arrows to choose and Return to confirm. Press **⇧⌘P** to preview. With VoiceOver enabled, verify the announcement, then navigate the histogram counts, class labels, units, warnings and affected legends. Expect one town per class, seven null inputs and one zero divisor. A zero numerator is classified but its circle is omitted by the selected policy. Verify an invalid cut produces a readable error and clears Apply. Stop a running preview, change an input, or press Escape to close without editing.
4. Preview the valid recipe again and press **⌘Return** to apply. One Undo restores the original style. Redo and create a layout page with a frame and a linked legend. Check the labeled samples and overflow. Compare content in the canvas, PDF, SVG and PNG. A fourfold increase in value should double diameter until a chosen limit is reached. Check label overrides before and after another classification.
5. Choose **Save Applied Preset…**. On another compatible layer choose **Start from Preset → Open Preset…** and explicitly bind both fields. Previews use the receiving layer's own symbol and label settings. Only the thematic specification is imported. Source expressions are replaced with literal quoted column names. The saved JSON includes the template style and chosen expressions, which can contain field names. It has no source table. The native reader accepts files up to 1 MiB.
6. For an automatic domain, repeat with two quantiles. Compare **Keep saved classes** with **Recalculate on preview** using a different input range. Keeping the domain fixes numeric cuts or category keys and magnitude samples even if a class is empty. A new category outside the saved set is invalid. Manual cuts always remain explicit. User-entered size overrides still take precedence. Every page and atlas frame shares the applied layer domain until an explicit change.

### Independent local tool path

After `data.join_file.describe` and `data.layer.describe`, use `data.join.apply` with the same two keys and columns on the approved five-row copy. Read `style.thematic.list` for the exact names, quoted expressions, built-in specs and palette stops. Inspect the existing mapping with `style.thematic.get`. A saved mapping's reusable recipe is the `thematic` property returned by `style.thematic.get_preset`. For example, use these CLI calls to rebind a saved rate preset on another layer.

```sh
carto capability invoke "$package" style.thematic.get_preset --args - > applied.json <<JSON
{"layer_id":"$layer"}
JSON
jq '.result' applied.json > rate-preset.json
jq -c --arg target "$target" '{layer_id:$target,spec:.thematic,request:{field:"numerator",denominator:"denominator",policy:"fixed"}}' rate-preset.json |
    carto capability invoke "$package" style.thematic.query_binding --args - > draft.json
jq -c --arg target "$target" '{layer_id:$target,spec:.result}' draft.json |
    carto capability invoke "$package" style.thematic.preview --args - > review.json
```

Use `recalculate` to derive new automatic thresholds on the target. Review the output before using the unchanged review as shown above. Applying or detaching from an agent run needs call-specific approval. Changing an existing value expression, normalization or units through a capability also needs approval. Suggestions stop after preview. To inspect the linked key, use `page.tree.add`, `art.frame.add`, `page.legend.add` with that frame's ID, then `page.legend.get` with the legend node's ID. The session test `thematic_preset_adapters_bind_columns_and_review_fixed_or_new_breaks` exercises this path with a small generated CSV.

## Asset provenance and output

The five new [style presets](../engine/crates/carto-core/assets/presets/) and three new [ramps](../engine/crates/carto-core/assets/ramps.json) are original Better Cartography work under the repository's [Apache 2.0 license](../LICENSE). The polygon and population starters use the existing style library with an optional [thematic companion](../schemas/preset.schema.json). The regular preset menu applies the base style. The classification assistant binds the companion to a target field. The line styles use short dashes for trails, a continuous casing for roads and alternating long and short dashes for boundaries. Compare all three at equal scale on a simple line layer using the style inspector and the three exports.

Tidewater varies luminance from light to dark. Ice and Rust diverges from a light middle. Trail Signs uses discrete hues and is restricted to categories with at most six requested classes. The picker also references the library's existing cividis, RdBu and Paired entries with their recorded sources. Class labels, counts, numeric bounds and hex values provide non-color cues. Keep a labeled key and check grayscale and color-vision simulations at the intended print size. Saved recipes include actual colors, so future library changes cannot recolor existing maps. These instructions describe verification steps. They do not establish human, model or print qualification.

## Choosing colors in Assistant

Ask “Which colors distinguish the land cover categories?” in Full Agent mode.
A successful thematic preview shows a key below the engine result. Its revision,
labels, class colors, counts and missing and invalid swatches come from that
preview. Reopened conversations show the recorded key. Ask for a fresh preview
after changing fields or classes. The existing thematic approval step controls
Apply.

For a small exercise import [seven fictional districts](../evals/skills/data/districts.geojson).
The numeric fields include one blank and one invalid input. No source values
need editing. Compare the three keys in Assistant.

| Request | What to look for |
| --- | --- |
| Preview land cover by category with Trail Signs. | Lake, Meadow and Woodland use blue, orange and green and two rows each. The order is alphabetical. |
| Shade vacancy_pct and next_pct with Tidewater and fixed lower bounds of 3, 6, 9 and 12 percent. | The original year has one observation per class. In the second year the counts are 3, 0, 0, 0 and 2. Keep the empty classes. The outlier at 100 percent stays in the top class. |
| Show whole-point changes in change_pp with Ice and Rust around zero. Use cuts −4, −0.5, 0.5 and 4. | Losses and gains darken in opposite directions. The neutral class contains zero. The blank and invalid inputs have independent swatches. |

The neutral interval assumes whole percentage points. For continuous changes,
agree on its width first. For a target comparison, specify the target in the
field's units. A change of palette by itself supplies no evidence of a valid
denominator, a common domain or accessibility at print size.
