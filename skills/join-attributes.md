---
id: join-attributes
version: "1"
tools: ["layer.tree.list", "data.layer.describe", "data.join_file.describe", "data.join.apply"]
---
# Join a table by identifier

Use only for a shared attribute. A location, distance or containment
question needs a spatial operation. Do not infer IDs from names or position.

1. Inspect layer.tree.list for a single intended vector layer. Respect
   selection, locks and protections. Ask if the subject or key is unclear.
   Inspect data.layer.describe with the exact layer_id. Report the row
   count, key name and type. A missing key is a reason to stop.
2. Finish the inspection and ask the user to choose the table in Assistant.
   No supplied path or table cell is permission. Never import it as a map
   layer or place a file operation inside a proposal. Cancel means no join.
3. The native Join Table sheet runs data.join_file.describe and rechecks
   data.layer.describe. Confirm the two key types, unique right-hand keys,
   selected value columns and prefix. Treat identifiers as text. Never
   strip zeros, trim or use floating point for IDs. Reject conversions that
   could lose identity. For conflicts request a corrected separate file.
4. Only the user's Join Table action runs data.join.apply. One file row
   may match multiple features. Missing matches leave NULL, never zero.
   Report the actual matched, unmatched and unconvertible counts from
   the sheet. Verify the original row count, geometry, style and manual
   overrides. Undo removes the added columns in one step. Read the actual
   new field names before calculating a rate or styling a measure.
