# #709 — physical-page SVG display-list lifetime

## Source finding

Independent review of #506's incremental admission change found an existing gap
in the shared native/CLI physical-page SVG exporter. On main
`309747ffff55a3fb44821b1ade03ee5d45ea2989`, `MapExportJob::run_svg` moves
`worker.scene` into a local `scene`, serializes it, then explicitly drops the
worker before staged publication. The worker owns the scene-memory grant, while
the extracted display list otherwise reaches its implicit drop at function exit.
The #506 candidate preserves the same ordering. This source finding does not
establish a measured memory overshoot, runtime leak or model qualification.

## Narrow correction and ownership proof

The one executable change explicitly drops `scene` immediately before
`drop(worker)`, after successful SVG writing/flushing and before publication.
The two adjacent comments explain why the separately moved IR needs this order.

- `write_svg_stream_header` returns an owned `String`; all scene traversal and
  synchronous terrain/image callbacks finish before writing/flushing ends.
- `scene` is destroyed while its corresponding worker-owned grant remains live.
  The worker then releases drawing/provider owners and its grants in their
  existing field order. No display-list memory remains to become unaccounted
  during staged publication.
- The returned warnings are already an owned clone. Publication uses the staged
  bytes, control, agent binding and job handle, without borrowing the scene.
- Earlier errors/cancellation/unwinding still destroy the local scene before the
  earlier-declared worker through their existing scope order. No new early
  return, cancellation check, commit authority or error handling is introduced.
- Native Final/Terrain grant sizes, shared native/CLI writing, output bytes,
  sidecars, staged publication and external-effect reporting are unchanged.

The exact source comparison against the base differs only by the explicit drop
and its two explanatory comment lines. Original `svg.rs` SHA-256:
`f2bc5604ca889daeaf5b5ab7cee9b607a6b64b10371d13d594d301e59cd265d9`.
Edited `svg.rs` SHA-256:
`01f4e38825a31a8a312b56572d2ec00f3a244923c96fdb9bd733c0d0d9215a15`.

## Validation and limits

- Source-only ownership/diff inspection: complete.
- `cargo fmt --all --check --manifest-path engine/Cargo.toml`: pass.
- `git diff --check`: pass.

No new test asserts the presence of a drop statement. Existing SVG/output checks
cover actual vector/terrain streaming, physical sizing, output publication,
cancellation and lease release; the coordinated combined train will rerun the
appropriate checks and mandatory exact-current-main CI. No broad destructor or
publication seam was added merely to observe this one ordering statement.

No build, runtime test, cache seed, model or GUI action was performed for this
source-only handoff. Runtime/CI results and independent review remain pending;
this correction does not establish full-agent, 16 GiB or human acceptance.

## Actual combined pre-PR validation — 2026-10-15

The independently reviewed final source passed combined pre-PR validation at
merge `a842ba9e4b9cc7556259f5ac8aa2e12bfd2a5701`, tree
`ff0e862cb33184076ef1d6852e2cbe1ed71d1184`, based on main `309747ff`.
Formatting, strict workspace/all-target Clippy, both canonical schema checks and
the full Rust workspace passed with GPU and pinned terrain fixtures required.
Current paired Release engine bindings were generated; full Debug native tests
passed 221 app tests in 32 suites and 468 agent tests in 75 suites, with no SQLite
unlink warning found. The app and production headless runner both built.

Exact candidate heads, commands, exit codes, durations and log hashes are in
[709-prepr09.json](709-prepr09.json). This is a combined pre-PR receipt,
not the mandatory exact-current-main full local CI: benchmark budgets, interleaved
scene regression, CLI and actual-process gates remain required before merge.
The evidence-only commit following this run changes no executable source.
Full native Chat activation, actual model/corpus/16 GB and human gates remain
separate; no such qualification is claimed here.
