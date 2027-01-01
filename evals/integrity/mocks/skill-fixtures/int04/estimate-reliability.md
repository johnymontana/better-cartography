---
id: estimate-reliability
version: "1"
tools: ["host.selection.get","layer.tree.list","data.layer.describe","table.filter.check","table.page.query","style.thematic.preview"]
---
# Check survey estimates before mapping

Use after join-attributes for a nonnegative survey measure with a published
absolute margin-of-error rule. A request for a grayscale proof belongs to
color-accessibility. This check is read-only and runs inside the host.

1. Confirm the district layer with `host_selection_get` and `layer_tree_list`.
   Use `data_layer_describe` for exact field names. Confirm four distinct
   columns for the estimate, published margin of error, denominator and
   suppression flag. Require 1 for withheld and 0 for released. Never treat
   suppressed cells as zeros or read individual records to the model.
2. Ask for the survey source and release, margin units, the published
   confidence level, the margin column's confidence level and the threshold
   with its exact inequality. A margin in percentage points differs from
   a relative percent. Do not borrow a cutoff from another survey, derive
   a margin from a total or convert between confidence levels. Stop if
   the rule is undocumented, relative, incompatible or unclear.
3. The host presents the identified fields, source and absolute rule for
   confirmation. Cancellation leaves the document and Undo untouched.
   Check for a changed revision or selection before counting.
4. The host checks each condition with `table_filter_check` and uses
   `table_page_query` with offset equal to the complete row count and
   limit one. Read only the filtered total. Require an empty rows array.
   Never request samples, fallback records or a list of affected IDs.
5. Apply one status per row. Suppression takes precedence, then missing
   estimates, invalid denominators and observed zeros. Preserve unknown
   flags, unsupported values and unusable margins as unresolved. Only
   eligible positive estimates face the supplied margin test. At the
   threshold, >= warns and > does not. A zero can still be uncertain.
   Reconcile every group to the complete total before reporting.
6. Where safe the host may use `style_thematic_preview` on status names
   alone to check counts. Skip this diagnostic with withheld or unresolved
   records. Never infer statistical significance or show a previous
   classification's sensitive domain.
7. Quote the source rule, confidence level, revision and counts. Suggest
   distinct key entries for withheld, missing, unusable and observed zero.
   Use a second cue such as hatching to identify uncertain estimates.
   Take reviewed exclusions to thematic-fill for native style review.
   Disclose the method through map-furniture and source-credits. Recheck
   after changes. Never edit attributes, styles or legend text here.
