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
