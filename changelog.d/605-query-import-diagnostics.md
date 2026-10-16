Bound standalone SQL replies through the shared engine path and report explicit
whole-row truncation in `data.database.query` version 2 and `carto sql`. Vector
imports report structured CRS and retained geometry observations through invoke
and CLI warnings, retaining the original facts for keyed retries.

Numeric query admission also accounts for the existing Swift result carrier:
unsigned integers above Int64.max and negative zero omit their whole row with
`numeric_precision`; cast to VARCHAR for native exact text.
