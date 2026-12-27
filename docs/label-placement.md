# Reviewing labels before publication

## In the app

Select a vector layer and open **Style**. Choose a rule and add or select its label symbol layer. Rule filters are DuckDB predicates. The minimum and maximum scale denominators are inclusive. Use disjoint ranges when you want a single class, such as the full trail name at large scales and an abbreviation at smaller scales. A feature can match more than one rule.

Expand **Name fallback**, choose the preferred, abbreviated and local-language columns in reading order and click **Use first nonblank name**. This replaces the Text expression with editable SQL. A column name is quoted as an identifier. For example, a visitor map might use

```sql
COALESCE(NULLIF(TRIM(CAST("name_fr" AS VARCHAR)), ''),
         NULLIF(TRIM(CAST("abbr" AS VARCHAR)), ''),
         NULLIF(TRIM(CAST("name" AS VARCHAR)), ''))
```

Fields are read from the current source at draw time. Missing columns are SQL errors. Null and blank values fall through to the next choice. When all choices are blank there is no automatic label request. Explicit manual text is still used and an intentional hide still appears in the report. An edit belonging to a stable feature ID survives attribute updates, undo, redo and save/reopen. For a replacement source, check that its feature IDs still refer to the same rows before transferring edits. Vector-tile IDs are snapshot scoped.

**Backplate** offers three original presets. Road, Trail and Callout fit the existing label text and halo inside an outer coloured path and an inset white path. The padded box is used for candidate placement, fixed obstacles and leader attachment. A straight shield receives 4 pt padding on each side, a maximum of 128 Unicode scalar values on one line and a maximum padded size of 512 × 256 pt. Longer names receive a `shield_limit` reason without silently changing the text. Point labels use their regular candidate positions and optional leaders. Areas use an upright label. Lines use one shield at the centre of the longest visible run. Repetition and curved text are available on ordinary labels. A manual anchor or angle applies to the whole symbol. All three presets use the standard map paths and shaped text in the shared display list.

**Suppress duplicate names** applies to exact resolved text in one layer, rule and label symbol. Visible hand edits have precedence, even when several share a name. Otherwise the lowest visible feature ID wins before placement. A hidden edit never consumes a name. A winner that cannot fit stays unplaced. Clearing the option restores independent placement. A new project reader (24) is needed only when a layer uses a backplate or suppression.

## Finding and fixing a label

Select a layer, open **Data → Label placement** and choose **Refresh labels** after the canvas settles. Use Tab to focus the feature picker, arrows to select a row and Space to activate a focused button. **Select** sets the feature and label in document selection. **Zoom** centres the feature using the existing selection zoom. **Reset** removes that feature's manual edits across all its label classes in one undo step and respects layer and group locks. Refresh after edits or navigation. The report describes the last settled canvas scene. It may extend beyond the visible crop during interaction.

Print preflight checks offline map frames with their own views, overrides and rotations. A `LABEL-01` warning gives unplaced and clipped counts plus up to eight example IDs per affected frame. A note reports unavailable map data. Hidden and deliberately suppressed requests do not trigger that warning.

## CLI and assistant

```sh
carto label inspect Visitor.bcarto --width 800 --height 600
carto label inspect Visitor.bcarto --extent -111 43 -110 44
```

The inspection leaves the package untouched. It calls `label.preview.render` and passes the returned `preview_id` to `label.placed.list` in the same session. Without a preview ID the latter operation retains its canvas-array contract. Re-render if the revision or sources change. The preview is limited to 1024 px on each side, 2048 measured placements and 4096 measured glyph collision pairs. Narrow the extent to investigate a particular crowd.

Each `placement.decisions` row covers one visible feature and class. Its ID combines layer ID, feature ID, zero-based rule index and symbol-layer index. Reordering the style changes class indices. The report counts repeated copies under `placed` and groups with usable candidate positions under `candidates`. At least one drawn copy counts as placed. Partial or entirely off-map manual labels count as clipped. Totals cover all requests. Up to 256 rows are returned, ordered by unplaced, clipped, hidden, suppressed, placed, then layer drawing order, class and feature ID. Row text is limited to 128 Unicode scalar values. Check `truncated` before inferring absence.

A failed request can name an observed blocking label or the scene-local obstacle index and bounds. The blocker is an example from the final placement. `evidence_limited` flags the 100,000 box comparison limit. A lack of candidate geometry, a measurement failure and an unsuccessful search have separate reasons. Automatic placement does not judge readability, missing translations or every collision between manual edits. Glyph collisions in a preview are reported separately.

To fix a specific feature, inspect its row, the current layer style and `label.override.list`. Keep other labels unchanged. Stage a `label.override.set` step for that layer and feature at the inspected revision, preserving fields the editor did not request changing. Its position is in source coordinates. Honour locks and live preservation or region constraints. Review the staged map before applying. For broader glyph overlap repairs the existing bounded staged workflow remains separate.
