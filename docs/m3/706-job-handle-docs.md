# #706 — restore the JobHandle documentation association

## Observed warning

The combined pre-PR Rustdoc run on source `998b0d70`, based on main `309747ff`,
completed with 11 warnings. One was an unresolved `Self::finish` link attached to
`PhysicalJobLease`, which has no `finish` method. The existing three-line comment
actually describes the runner's `JobHandle` and had been displaced by insertion
of the private physical-lease type. The preserved warning is in
`/tmp/m31-prepr-train03-20261015/rustdoc-private.log`, lines 114–120.

This issue corrects that association only. It does not establish that unrelated
Rustdoc warnings are resolved or infer a runtime ownership defect.

## Change and source-only proof

The isolated worktree starts from origin/main
`309747ffff55a3fb44821b1ade03ee5d45ea2989`. Move the exact existing three `///`
lines from immediately before `PhysicalJobLease` to immediately before
`pub struct JobHandle`. The comment's text and `Self::finish` link are unchanged.
Add a narrow two-line `PhysicalJobLease` description identifying its registry
physical-work marker and its drop order after `JobHandle`'s callback/journal
owners. No executable Rust, resource lifetime, cancellation behavior or schema
changes.

At this main revision, there was no separate `PhysicalJobLease` docblock to
preserve. Its new description matches the existing `JobHandle.physical` field's
ordinary comment about dropping last, after callback/journal owners and during
unwinding. That ordinary field comment is unchanged.

A byte comparison against the base confirms:

- Removing only lines whose trimmed bytes start with `///` gives byte-for-byte
  identical `jobs.rs` content before and after the edit. Its SHA-256 is
  `fdced96192480fc7ec8a07071eaa1ae6524c4ec7ae2fb3a2a3a808ee67a3034c`.
- Every original `///` line is preserved; the documentation-line multiset adds
  only the two new physical-lease description lines. The three `JobHandle` lines
  are relocated without rewriting.
- Original `jobs.rs` SHA-256:
  `cca1f1299add98c77573bf66ac3da0597c21df80e5b0c20834e33ec397db04ca`.
- Edited `jobs.rs` SHA-256:
  `61f3c75a6a1139a1bd805ecc85c888ddc379c86960e318f8b9734102f0cb14aa`.

## Validation and remaining gates

- `cargo fmt --all --check --manifest-path engine/Cargo.toml`: pass.
- `git diff --check`: pass.
- Exact non-documentation byte comparison and documentation-line multiset check
  (original lines preserved, only the two physical-lease lines added): pass.

No build, cache seed, model run, generator or GUI action was performed. Root owns
the active native validation window. Regenerating and inspecting private-item
Rustdoc, the remaining required pre-PR checks, review and exact-current-main local
CI remain pending before this change can be merged. No full-agent, real-model,
hardware or human acceptance is established by this documentation correction.

## Actual private-item Rustdoc verification

The combined native continuation at merge
`dd61b3e556585402a231338ebfa5e859e46991ab`, tree
`0580db967dfeca80b8e297368643ab6c27967f3d`, ran
`cargo doc -p carto-session --no-deps --document-private-items` successfully.
The generated JobHandle docblock contains the original runner description and
its `finish` link resolves to the actual public JobHandle method anchor. The
private PhysicalJobLease docblock contains only its physical marker/drop-order
description. The misplaced `Self::finish` warning is gone; ten unrelated
private-item documentation warnings remain. Exact paths, HTML/log hashes and
extracted docblocks are in [the inspection receipt](706-rustdoc-inspection.json).

The earlier final05 combined pre-PR run passed format, strict workspace/all-target
Clippy and both canonical schema checks, then failed an unrelated real remote
preview test under the shared terrain-memory ledger. That failed run remains at
`/tmp/m31-prepr-final05-20261015/receipt.json`; the independent native continuation
is not a passing Rust/full-CI receipt. Required exact-current-main local CI remains
pending. This documentation-only delta does not change runtime behavior.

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
[706-prepr09.json](706-prepr09.json). This is a combined pre-PR receipt,
not the mandatory exact-current-main full local CI: benchmark budgets, interleaved
scene regression, CLI and actual-process gates remain required before merge.
The evidence-only commit following this run changes no executable source.
Full native Chat activation, actual model/corpus/16 GB and human gates remain
separate; no such qualification is claimed here.
