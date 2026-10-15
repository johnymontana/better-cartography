# Read-only standalone SQL inspection — #615

Source checkpoint based on accepted main
`309747ffff55a3fb44821b1ade03ee5d45ea2989`, 2026-10-15. This is source and
regression-test intent, **not executed runtime evidence**. #615 remains open.

## Shared behavior

`Database::open_read_only` uses DuckDB's `AccessMode::ReadOnly`. It retains the
shared runtime configuration and `STORAGE_VERSION` setting; it does not change
the format of files created by writable connections. It disables extension
auto-install/auto-load and never calls `INSTALL`. Initialization uses the existing
signed bundled spatial `LOAD`, or the already-installed development extension,
then the same per-connection `CREATE OR REPLACE TEMP MACRO` helpers. No persistent
table, macro or session setting is written to the inspected file. A missing
development extension fails initialization rather than downloading during a read.

The shared `query_database` function uses this connection for both
`data.database.query` and the existing thin `carto sql` command. A missing file is
still refused without creating it. A typed `SessionError::DatabaseOpen` retains
the file path and original `DataError` cause when opening or initialization
fails; the capability reports that as `failed`, rather than malformed `/query`.

`Database::query_json_classified` reuses the existing SQL wrapper, own-table
catalog, parse-only connection and `one_select` guard. It distinguishes known
guard/parse/bind input refusals from catalog-access, preparation, execution and
row-conversion failures. The existing `query_json` API delegates to the same
implementation and unwraps the classified error to its original `DataError` for
existing callers. Failed statements still drop before connection recovery.

The pinned duckdb-rs prepare API exposes only a generic failure code and message.
Preparation therefore recognizes only trusted top-level `Parser Error:`,
`Binder Error:` and `Catalog Error:` prefixes. Guard-stage refusals recognize
the existing engine guard messages and those same classes. Unknown classes and
operational errors remain failures. Execution errors are never classified from
their text, so stored user data containing a parser-looking message cannot turn
a runtime error into an input refusal. A future DuckDB error-format change needs
review; this checkpoint does not claim structured error classes unavailable in
the pinned API.

SQL protections, table/function allowlists, extension signatures, packaged
resource loading and default storage compatibility are retained. #605 owns
result row/byte limits; this issue does not change result collection or formats.

## Regression source

The new Session-level tests use real DuckDB files and both the shared function
and actual `data.database.query` invocation:

- A read-only connection and its clone reject raw persistent DDL. While the
  clone remains alive, a second process performs the real shared query and
  capability invocation successfully, while a writer in another process fails.
  This distinguishes a shared reader lock from a write-capable exclusive open.
- With a real writable connection held by the parent process, a child verifies
  that query opening returns `DatabaseOpen` and the capability returns `failed`.
  This uses an actual process file lock, not a same-process configuration clash.
- A non-DuckDB file retains its bytes, modification time, length and permissions;
  its opening path/cause remains available and it is not blamed on `/query`.
- Successful read-only queries preserve database bytes, modification time,
  length and permissions and leave no WAL. Queries are still guarded against
  DDL, multiple statements and external-file reads. Parser, binder and catalog
  input failures remain `/query` `format` errors.
- A real `error(message)` query reads parser-looking text from a stored row and
  must report an execution failure. A later valid query still succeeds, with the
  database unchanged. Capability checks also retain revision zero and no
  document change events.

The helper subprocess test returns without work in an ordinary test invocation;
the owning lock regression explicitly invokes its three real probe modes.

## Checks and remaining validation

`cargo fmt --all --check` and `git diff --check` passed. No build cache was seeded;
no compilation, test execution, generator, model or GUI operation was run while
the exclusive #506 runtime window was active. Formatting parses source but does
not establish typechecking or successful execution of the regression cases.

Pending focused checks include `cargo test -p carto-session database_files::tests`
and the existing standalone import/query adapter and shared SQL-guard suites.
Run the full required formatting, strict workspace Clippy and workspace tests,
then exact-current-main local CI with GPU and pinned terrain fixtures required,
before merge. Independent review remains required. No actual-model, hardware,
privacy, corpus or full-agent acceptance is claimed here.
