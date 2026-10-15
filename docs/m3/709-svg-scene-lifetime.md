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
