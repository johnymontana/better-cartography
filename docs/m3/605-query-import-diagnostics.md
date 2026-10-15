# Corrected Rust development validation — 2026-10-15

The corrected source passed formatting, strict workspace/all-target Clippy,
core and capability generation/checks, 11 native bounded-query tests, all 26 data
adapter checks, three actual CLI cases and the complete GPU/fixture-required Rust
workspace. The workspace log records **1979 passing test executions** across 72
harness results, including one process-isolated `native_hook_child` execution.
Six existing ignored tests and two existing ignored doctests remain; no new test
was ignored and no explicit GPU/fixture skip message was reported. Named outcomes
agree with the reported totals; zero-test/filtered-out entries are not counted.

[Development check 02](605-development-check02.json) embeds the original receipt,
verified step-log hashes, actual focused test names, native carrier probes,
workspace harness results and retained ignore names. Its exact successful tuple is:

- Base: `b8010812e2c3680884c518378902b9b0b9d91082`.
- Executed source: `0975b43b6b4e810e2d2031006d843e1ee4141770`.
- Canonical-schema head: `15bdeb1ff3d18148361691718af3e8d58850481e`;
  its only change after the executed source is generated `schemas/capabilities.json`.
- Tested merge: `e32d3cde7694fc24679545e313859d748dc33de8`.
- Tested tree: `b01dc4324164693ab342a907a0501c7da70bebd5`.
- Original receipt SHA-256:
  `e7e654b342657e5a79440d94a70b1dc63ee7f970599a05e0d4e5cc9126dfe0b2`.

| Executed check | Passing test executions | Log SHA-256 |
|---|---:|---|
| Native bounded queries | 11 | `cdd756ea158245903a06fdb38fa12644654ed2535af4441b81615a5c561e9490` |
| Data adapters | 26 | `102d86b2408266c88784d2a6eface33c348a5c7f220e9f3c33d79260173317b3` |
| Actual CLI query/import | 3 | `90742c0a0cb3bb44ed841b78cebbed7142b64925c6a255b30322b48928d9755e` |
| Full Rust workspace | 1979 | `e33614f92593ad0f2d51660bcef103e93538263ef75aa629e6cc7139ff1a9114` |

The native probes observed exact integer carriers for Int64.max, Int64.max+1 and
u64::MAX, plus `-0.0` and `0.0`, directly and within nested struct/list columns.
Admission retained Int64.max and positive zero; larger unsigned integer tokens
and negative zero stopped the whole-row prefix with `numeric_precision`. Actual
ordered queries preserved the earlier admitted row and omitted the offending and
later rows, including a probed negative-zero carrier. The successful bounded v2
envelope retained truthful `truncated`/reason metadata and exact retained-row
byte counts. Native `CAST(... AS VARCHAR)` preserved u64::MAX text.

The raw/native tests also passed byte-limit precedence, malformed/duplicate-key
failure after numeric refusal, DECIMAL/BIGNUM/exponent checks and the retained
upstream positive-underflow normalization control. The new Session invoke test
preserved actual project JSON, revision, jobs and change events. Existing
process-isolated read-only sharing/file-byte checks and trusted open/input/runtime
error classification passed again in the full workspace run.

The correction accounts for Swift's existing Int64-before-Double carrier without
changing that shared carrier. Negative-zero identity is recognized from the
borrowed lexeme after scalar-byte admission; the checked Rust Number supplies
the unsigned-integer boundary before the existing exact decimal comparison.
The [earlier receipt](605-development-check01.json) and its original failures/passes
remain intact. Its old native ordinary-number test admitted u64::MAX and -0.0
under a Rust-only test contract; that historical pass did not establish faithful
Swift/model transport and is not reused as qualification of this correction.

**The actual Swift boundary test remains UNRUN.**
`BoundedQueryNumericCarrierTests` drafts a real Engine-exported standalone
database → ManifestTool → decoded/fenced Swift result check, preserving its
completed unkeyed import JobRecord baseline and database/project/revision/Undo
state. It needs fresh matching bindings and actual Swift execution. No scripted
outcome, old engine binary or Rust-only pass substitutes for that gate.

Independent SQL Stop and off-lock execution remain a separate M3.1 requirement in
[#728](https://github.com/johnymontana/better-cartography/issues/728), linked to
#505/#510/#691/#50 and blocked on #605 integration. These reply bounds are not
execution-memory qualification or a cancellation mechanism; no SQL Stop/off-lock
completion is claimed. Exact-current-main full local CI, paired app and running-app
checks, actual-model quality, 16 GB hardware and human acceptance remain separate.
Historical pending statements below describe their original checkpoints; the new
results supersede them only for the commands actually executed above.

# Historical development validation — earlier numeric contract

The [development receipt](605-development-check01.json) supersedes the historical
source-only checkpoints below. Source `5536362b`, based on accepted main
`b8010812`, passed formatting, strict all-target workspace Clippy, canonical
schemas, nine native bounded-query tests, the actual stored-empty diagnostic
control, all 25 data-adapter checks and all three actual CLI query/import cases.
The full GPU-required Rust workspace then passed **1976 tests**, with six existing
test skips and two existing ignored doctests. No new test was skipped.

Both earlier adapter failures remain in the receipt. Actual row-level evidence
corrected the fixture assumption: this GeoJSON reader retains the input empty
polygon as NULL. A separate actual stored `POLYGON EMPTY` control exercises the
positive empty branch through the exact private production diagnostic helper.
The parser refusal was already classified correctly; only its old expected
message changed. No broad error-text classification or source-geometry repair
was introduced. Independent review covered both corrections and the behavior-
preserving private helper extraction.

This is development evidence, not exact-merge full CI, running-app acceptance,
actual-model quality or hardware qualification. Those remaining gates stay explicit.

# #605 — bounded query replies and factual import diagnostics

Initially a source-only checkpoint, rebased onto accepted main
`b8010812e2c3680884c518378902b9b0b9d91082`. Root's later focused development
validation and its retained failures are recorded below. The root's exclusive
runtime allocation remains in force; the latest fixture correction has not been
compiled or rerun and claims no full-CI, app, model or GUI acceptance.

## Query contract

`data.database.query` version 2 returns:

```json
{
  "rows": [],
  "returned_rows": 0,
  "truncated": false,
  "truncation_reason": null,
  "limits": {
    "rows": 1000,
    "result_bytes": 262144,
    "row_bytes": 32768,
    "value_bytes": 8192,
    "cells": 16384,
    "columns": 64,
    "depth": 16,
    "tables": 4096
  },
  "result_bytes": 2
}
```

`result_bytes` is the actual UTF-8 JSON encoding size of the retained `rows`
array, including its commas/brackets and JSON escaping. It excludes the fixed
envelope, invoke wrapper and summary. Scalar/key limits include JSON quotes and
escape expansion; cell counts include keys and scalar/container values at every
depth, including the row object. The column limit applies to each root row.
The table limit bounds the existing SQL read allow-list inventory, with an
8 KiB native UTF-8 limit per identifier; an inventory overflow is a failure.

Replies retain a faithful prefix of complete rows. The first row that exceeds
a bound and all later rows are omitted, with `truncated: true` and a reason.
No cell is clipped and no total row count is invented. A received numeric lexeme whose
exact decimal value cannot survive JSON value conversion and reserialization
stops the prefix with `numeric_precision`. This includes lost fractional
DECIMAL digits, large BIGNUM values, unsigned integer tokens above Int64.max,
negative zero and nonzero exponent overflow/underflow. Equivalent
exponent/trailing-zero encodings retain their value; positive zero, Int64.max
and ordinary integer/DOUBLE results are admitted when their serialized decimal
value is unchanged and the existing Swift carrier can preserve that value.
SQL `CAST(... AS VARCHAR)` preserves an unrepresentable number's exact text. Malformed/duplicate-key JSON and observed operational errors fail
the query rather than becoming truncated success. Truncation stops fetch; it
does not certify that unseen later rows would execute without error.

Numeric admission preserves the JSON carrier it actually receives. It cannot
recover precision already lost inside DuckDB expressions or JSON conversion.
In particular, the pinned yyjson parse inside `to_json(q)` normalizes a JSON
`1e-400` value to `0.0` before Arrow transfer. That actual-query/CLI fixture is
an explicit upstream-normalization control, not a precision-omission case.
Direct admission of a raw `1e-400` lexeme still refuses the whole row with
`numeric_precision`. Exact DECIMAL(38,20) and BIGNUM carrier checks remain strict.

The external/CLI path shares `query_database` and
`Database::query_json_bounded_classified`. It keeps #615's read-only database
open, opening causes/path, trusted guard/prepare input refusals and distinct
execution failures. The general internal `Database::query_json` and its
classified companion keep their established unrestricted API.

The actual result path streams native Arrow batches using the pinned
duckdb-rs fallible `stream_arrow` initialization / `step` pattern. SQL limits
the carrier to at most 1001 candidate rows and replaces encoded rows exceeding
32 KiB with a NULL sentinel before Arrow transfer. The pinned DuckDB `strlen`
implementation counts UTF-8 bytes (`StrLenOperator::Operation`,
`duckdb/src/function/scalar/string/length.cpp` in the pinned libduckdb-sys source).
Native carrier lengths, byte buffers, value lengths and offsets are checked
before borrowed text is inspected or an owning JSON value is constructed.
This also bounds nested/binary results through their encoded row carrier.
The row inspection borrows syntactically validated `RawValue` carriers before
any SAX/DOM numeric conversion. Numeric admission checks the scalar byte cap,
then compares the original decimal identity with a checked candidate's actual
serialized decimal identity. Sign, significant coefficient digits and decimal
exponent are compared exactly; coefficient slices remain borrowed and exponent
arithmetic is checked. Negative zero and integer tokens above Int64.max refuse
before the existing Swift carrier can change their sign or integer precision.
Candidate conversion overflow and underflow are precision omissions rather than
malformed JSON.
Shape/string/key validation continues after numeric precision loss, so invalid
syntax, invalid strings and duplicate keys still fail. SAX inspection checks
columns, nested keys/values, depth and actual JSON encoding sizes before DOM
conversion. Metadata names use the same bounded native transfer approach
before owning name copies.

`carto-data` enables serde_json's `raw_value` facility for borrowed syntax-only
carriers; it enables no arbitrary-precision mode and does not change existing
`Number`/`Value` parsing semantics elsewhere. All borrowed carriers stay within
the current Arrow batch. Original numeric tokens are checked against the 8 KiB
scalar cap before candidate parsing; candidate scratch is bounded by that cap,
its encoded number is bounded by the existing integer/f64 representation, and
decimal identity comparison allocates no coefficient or exponent strings.

These are reply transfer/retention bounds, not a DuckDB query execution memory
qualification. DuckDB can allocate for expressions, large individual source
values, `to_json`, sorting and other execution work internally. A carrier batch
can contain up to 1001 × 32 KiB of encoded row bytes, independently of the
256 KiB retained rows cap. The table inventory has its own bounded batch.
This change does not qualify an actual 16 GB machine or claim an RSS ceiling.

`carto sql` retains JSONL stdout for admitted rows. Truncation is an explicit
`warning: {"code":"query_truncated",...}` JSON record on stderr containing
returned count, reason, byte count and limits. Exit status remains success for
this explicitly partial result; clients requiring completeness must inspect
stderr. Narrow projections/filters or explicit SQL pagination retrieve more.
The shared result is obtained before printing, so an observed query failure
cannot publish successful partial stdout.

## Import facts and compatibility

Fresh vector document imports add `import_diagnostics` beside the existing
flat `LayerSummary` fields; they do not wrap or change those fields. Standalone
database import adds the same field beside its established result fields.
Diagnostics include typed `warnings`, source/applied CRS (and explicit bounded
presentation omission flags), and actual retained geometry observations.
Raster routes and historical job records without recorded diagnostics return
null rather than inventing clean-input evidence.

`assumed_crs` names the fallback actually chosen by document preparation when
neither geometry metadata nor the source driver reports a CRS. Source CRS
resolution still feeds the existing projection behavior independently of the
bounded diagnostic display. Standalone import chooses no layer projection and
reports `missing_source_crs` instead. GeoJSON's driver-reported format default
is a reported CRS; absence of an explicit GeoJSON CRS member does not by itself
produce an assumption warning. Tests create an actual Shapefile with no `.prj`
to exercise missing provenance deterministically.

`invalid_geometries_retained`, `null_geometries_retained` and
`empty_geometries_retained` report actual aggregate observations of the imported
table. Diagnosis does not remove or repair those geometries. These categories
are observations and need not be disjoint. `retained_rows` is the actual table
row count; `dropped_source_features` is null because the reader supplies no
trustworthy skipped-feature provenance. No difference between unrelated counts
is presented as a dropped-feature count.

Document preparation, publication, undo and the shared import registry remain
the same paths. The diagnosed companion Session methods preserve legacy
`LayerSummary` return types on the existing methods. Successful job results
record the original diagnostics, so keyed replay returns those facts without
reopening a missing/changed source. CLI `add` reports warnings only after its
document save succeeds; standalone `import` reports its actual import warnings.
Native callers retain their existing APIs; no Swift behavior is added.

[#519](https://github.com/johnymontana/better-cartography/issues/519) and
[ADR 0012](../adr/0012-capability-registry-and-operation-contract.md#ids-units-and-versioning)
say that a version is bumped “only by an incompatible change of `arguments` or
`result`”; their examples include a changed type and a new required argument.
The query bare array becoming an envelope is an incompatible result type change,
so its version is 2. Imports keep version 1: every established result field,
type, unit and argument remains, and the extra diagnostics field is additive.
No existing consumer is required to supply or parse it. The manifest document
shape/schema version is unchanged.

## Source checks and pending validation

Static formatting and `git diff --check` passed before the source checkpoint.
The accepted #615 read-only/error tests now inspect the bounded envelope and
continue to cover actual reciprocal process locks, unchanged file bytes,
permissions/mtime, invalid databases and parser-looking runtime user data.
New focused source regressions cover:

- Actual streaming prefix/exact-cap/empty results; UTF-8 and escape expansion;
  large text/binary/nested values; columns/cells/depth; metadata admission;
  trusted input/runtime classes; recovery; numeric precision and malformed JSON.
- Actual DECIMAL(38,20), 400-digit BIGNUM and JSON exponent overflow carriers;
  direct raw-lexeme underflow refusal and actual upstream normalization control;
  ordinary integer/DOUBLE and equivalent decimal encodings; retained
  prefix byte/count metadata; VARCHAR remedies; malformed/duplicate-key controls
  after an unrepresentable numeric value; CLI stdout without rounded data.
- Actual no-CRS Shapefile import through file/vector invoke, original diagnostic
  replay after source deletion, undo/redo, standalone provenance and GeoJSON
  defaults; retained invalid/null/empty observations; bounded invoke version 2.
- Real CLI JSONL/truncation metadata, failure stdout, document `add` warnings,
  reopened document and standalone import warnings.

Independent source review of checkpoint `6cf8f13d` found two P2 numeric issues:
fractional DECIMAL digits could be rounded by the owning JSON conversion, and
valid very large BIGNUM values could fail in the budget parser before the old
integer admission check. The borrowed numeric admission described above
addresses both and replaces unreleased `integer_precision` with the broader
`numeric_precision` contract. Independent re-review of `70c0928b` confirmed both
production findings fixed and identified the actual JSON-underflow fixture as
expecting a raw token already normalized by DuckDB. The fixture correction
above awaits a narrow final source re-review; it changes no admission behavior.

## Retained focused development results and fixture corrections

Root development attempt01 used source head
`3673910290c4b4187238aaa27c88eee8abdda723` against base `b8010812`, then generated
and retained canonical schemas at `edd67ff219c894b70730aa23e00ce155bf3bd2d0`.
Its tested merge was `920a0f8fa4d319df8c2b9ad867915bceb869c98a`, tree
`880701852714a68d2fd056143a5258e5e57704f9`. Format, strict workspace Clippy,
both canonical schema checks and all nine native bounded-query tests passed.
The data adapter filter passed 23 of 25 tests; two fixture expectations failed.
The receipt sets both GPU and terrain-fixture requirements. This was focused
development validation, not full CI. Original evidence is retained unchanged:

- `/tmp/m31-dev605-20261015-attempt01/receipt.json`, SHA-256
  `bb1ca73ae16a1cad1c3a345dff3a09a2b8957976ab66276d00dd6633341694f6`.
- `/tmp/m31-dev605-20261015-attempt01/data-adapters.log`, SHA-256
  `93255b72a6b6575ac14be6d9055c1b6e56b35276afcf0d81ecc218fac3a858f2`.
- `/tmp/m31-dev605-20261015-attempt01/bounded-native-query.log`, SHA-256
  `ffded3c06e180f8e619858c12e71d51ac858e7b3bbe6513ae38ea73a28c88282`.

`geometry_diagnostics_report_retained_invalid_null_and_empty_observations` failed
at line136 because the actual retained invalid count was 2 while the fixture
expected 1. Those observation categories are not required to be disjoint. The
test-only correction first inspects each retained source-property `n` row with
native null/empty/invalid predicates, checks the bow-tie/null/empty/valid-point
baselines, and compares all reported counts and warnings with those observations.
The revised pinned-path expectation includes an empty+invalid overlap and a valid
nonempty negative control; its row-level assertions still require runtime
confirmation. All four features must remain stored; diagnosis still neither
repairs nor drops them.

`data_database_import_and_query_match_carto_import_and_sql` failed at line1388
after `refused()` had already required a `validation_error` at `/query` with code
`format`. Its old expected message was `Multiple statements provided`, while the
actual trusted guard returned `database error: Parser Error: syntax error at or
near ";"`. The bounded carrier adds another outer subquery, so the attempted
wrapper escape is malformed before statement counting. This is an input parser
refusal, not an execution failure. The test now requires that trusted parser
class and adds the identical escape to direct bounded-query input classification
coverage. The existing stored `error(message)` parser-looking user text still
must return `Failed`; no production classifier, trust boundary, query wrapper or
result limit changes. The adapter's following count query still proves the
attempted `DROP TABLE` did not execute.

The correction is source-only and preserves root's canonical schemas. Required
follow-up is independent source review, focused rerun, full required workspace
checks and exact merge-candidate local CI in a coordinated runtime window. Actual
native full-agent activation, actual 16 GB qualification, #683 transport and
broader M3.1 gates remain outside this issue's focused evidence.

## Second actual geometry-fixture result and source correction

The root's second focused run on `119630b38e2963dc0f3804fce049fd2cc36fd3c5`
passed formatting, strict workspace/all-target Clippy, both canonical schema
checks and all nine bounded native-query tests. The data-adapter filter passed
24 of 25 tests. The remaining geometry fixture failed its new row-level assertion:

```text
actual (n, null, empty, invalid):
[(1, false, false, true), (2, true, false, false),
 (3, true, false, false), (4, false, false, false)]
```

The four-feature GeoJSON path retains the input empty polygon as NULL. It does
not retain a stored empty geometry in this fixture. The earlier interpretation
that this row was both empty and invalid was an unconfirmed assumption and is
superseded by these actual per-row observations. The source test now requires
invalid 1, null 2 and empty 0, with the same bow-tie, NULL, normalized-empty and
valid-point controls. It compares all reported aggregates with the actual row
predicates and explicitly refuses an `empty_geometries_retained` warning for a
zero count. All four source-property `n` rows remain stored; normalization is
not relabeled as a dropped feature, and skipped-source provenance remains unknown.

The failed evidence is preserved unchanged alongside the first attempt:

- `/tmp/m31-dev605-20261015-attempt02/receipt.json`, SHA-256
  `68eea6610ac206d1b1ebf979ef63e97a4febfb9b86eecbe2b745d9703b357e33`.
- `/tmp/m31-dev605-20261015-attempt02/data-adapters.log`, SHA-256
  `a106916fbac167cfa7c5f346d311bfab811c1be2336d857a9bdc89388ae88990`.

To retain meaningful positive stored-empty coverage, the exact production
aggregate/CRS/warning block was moved unchanged into the private
`Database::imported_table_diagnostics` helper in `db/import_diagnostics.rs`.
`import_vector` is its sole production caller at the same post-import boundary.
There is no new public API, predicate, query, warning rule, CRS decision or
diagnostic timing change. The helper still observes retained data without
repairing or dropping geometry.

The unexecuted regression
`db::import_diagnostics::tests::stored_empty_geometry_diagnostics_match_actual_predicates_after_native_import`
first performs a real native GeoJSON import, then explicitly stores a DuckDB
`ST_GeomFromText('POLYGON EMPTY')` at one retained row. It observes each stored
row's actual NULL/empty/invalid predicates, retains known invalid/NULL/valid-point
controls and requires an actual non-null empty. Empty validity is not guessed:
optional native predicate values are preserved, and only true contributes to
the expected counts. The production helper must match those independent
row observations and emit the exact positive warnings, preserving actual CRS
and unknown dropped-feature provenance. This tests stored geometry classification;
it does not alter the original ImportSummary or claim that GeoJSON retained an
empty at its native import boundary.

This correction/extraction is source-only. Direct rustfmt and diff checks pass;
root's canonical schema changes are preserved. Independent source review,
compilation/strict lint, the corrected adapter/new stored-empty tests, actual CLI
query/import checks, full required workspace checks and exact-current-main CI
remain required. No new runtime or native result is claimed.
