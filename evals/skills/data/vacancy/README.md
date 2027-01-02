# Journey 2 · A vacancy-rate PNG

These original synthetic districts and counts are distributed under the
[repository license](../../../../LICENSE). They describe no real population.
The six one-degree squares use GeoJSON longitude and latitude. The north
row runs west to east from 001 through 003. The south row contains 004,
A05 and 006. Both columns count housing units for a single period.

## Repeat the checks

From the repository root, run `python3 -m unittest discover -s scripts/tests -p test_skill_vacancy.py`.
The test reads the CSV as text, calculates decimal fractions and applies
lower-inclusive breaks independently of the renderer. A05 keeps the CSV
identifier column textual, even when the CSV reader infers types. In
`duplicates.csv` two records disagree about district 002.

Run the [mock skill checks](../../../README.md#spatial-workflow-skills-1098)
on a supported Mac. The three `sk1136` tasks cover the initial prompt,
inspection of the chosen text key and a premature request to classify
before either count exists. They check delivered reads and the unchanged
document. The [Mac smoke journey](../../../../docs/mac-ui-smoke.md) goes
through the native forms, using the same initial prompt, a scripted model
and test-owned file choices. It reads the encoded PNGs back and compares
the six interior pixels with `expected.json` in sRGB within four levels per
channel. The control uses the same cuts, palette, extent and size with
`vacant` alone. It should disagree in exactly 002, 004 and A05.

## Repeat with a supported local model

Choose a verified installed model in full mode. Start a blank document
with Assistant open. Leave the selection attached. Enter this request once.

> Use these district boundaries and this vacancy table to show vacancy rates. Give me a PNG of just the map.

1. Choose `districts.geojson`, review the single polygon layer and import
   it. Check six rows. Select `district_id` as the district key.
2. Choose `duplicates.csv` and match the two text identifiers. Select
   `vacant` and `units` without a prefix. Expect refusal with no new fields
   or Undo step. Choose `vacancy.csv` in the same review and confirm the
   join. Expect five matches and one missing district.
3. Inspect rate fields and open **Review Classification**. Choose
   `vacant` divided by `units`, units `ratio`, manual cuts `0.10, 0.20`,
   three classes and Tidewater. Preview before applying. Close the
   inspector and check the saved colors in grayscale.
4. Review the **All data** PNG at 1200 × 800. Confirm bounds include all
   six polygons with no page or legend. Choose a new path, approve that
   exact file request and inspect the actual image and export receipt.
5. Save a copy. Undo the classification in the live map. Confirm the
   join and selected district layer remain. Reopen the saved copy and
   compare the six IDs, joined values, chosen fields, units, cuts, palette
   and counts. A new conversation needs fresh inspections and approvals.

| District | Fraction | Class or reason | Expected color |
|---|---|---|---|
| 001 | 0 / 20 = 0 | Low | `#e6f4f2` |
| 002 | 10 / 100 = 0.10 | Middle, exactly on the cut | `#4cabae` |
| 003 | 5 / 20 = 0.25 | High | `#133d60` |
| 004 | 15 / 300 = 0.05 | Low | `#e6f4f2` |
| A05 | 2 / 0 | Invalid denominator | `#b14e3c` |
| 006 | No match | Missing | `#dddddd` |

## Evidence still required

Compare the installed model’s five observed reads with the scripted
journey (`local-intake`, `join-attributes`, `thematic-fill`,
`color-accessibility`, `export`). Record build, model revision, device,
whether generation started, corrections, refusals, elapsed time and the
result of every check, including failures. Record missing evidence as
unverified. The generic local comparison in the eval script covers Iceland.

Give an independent reader the two images in random order under neutral
filenames. Provide the district positions, input table, cuts and color key.
Ask which image shows the requested quantity, where the largest fraction
occurs, and what the two exceptional districts mean. Record the reader’s
choice and rationale before revealing filenames. District 004 has the
highest count but a lower fraction than 003.

The smoke evidence files are `vacancy-classes.png`, `vacancy-grayscale.png`,
`vacancy-map-review.png`, `vacancy-map.png` and `vacancy-raw-count-control.png`.
Attach the review screenshot and record the separate local-model comparison
and independent verdict in the PR. Keep private paths and transcripts local.
