# #519 Harden capability manifest consent, types and reserved rows

## What shipped

- `engine/crates/carto-session/src/capabilities/layer.rs`, `host.rs`: `layer.lock.set`
  (implemented, #322) and `host.terrain_authoring.set` (host-only, #326) now have the
  prerequisites `[open_document, user_consent]`. No other column changed.
- `capabilities/mod.rs::row_problems` refuses a row whose id is in
  `policy::PROTECTION_ROWS` when it lacks `Prerequisite::UserConsent`. `policy::rule_for`
  is unchanged. It tests `PROTECTION_ROWS` first, so both rows still answer
  `Approve { reason_code: "policy.protection_change" }`. The `PROTECTION_ROWS` doc comment
  in `policy.rs` now describes this.
- `capabilities/mod.rs`: `pub const RESERVED: &[&str] = &[]`, placed next to
  `EFFECT_OF_TARGET`. It is enforced by three rules:
  - `row_problems` refuses a `pending-adapter` row with `Bindings::NONE` that is not in
    `RESERVED`.
  - `row_problems` refuses a reserved row that is not pending or that cites bindings.
  - `validate()` refuses a `RESERVED` id that is not a row.

  The list is empty on 28cc463. A pass over `schemas/capabilities.json` found no
  `pending-adapter` row whose four binding lists are all empty. #496, #43, #497, #324 and
  #502 gave every former reserved row bindings. The `Availability::PendingAdapter` doc
  comment, which is also the schema `description`, now reads "exists ... or is reserved".
- `capabilities/export.rs`: `export.raster.run`'s `bits` argument changed from a string
  enum `["8","16"]` to `integer`, documented "TIFF bits per sample: 8 or 16.". The row
  stays at version 1. The range check belongs to #506's handler.
- `schemas/capabilities.json`, `schemas/capabilities.schema.json`: regenerated with
  `cargo run -p carto-session --example capabilities`.
- Tests:
  - `capabilities::tests::protection_rows_carry_user_consent`
  - `capabilities::tests::reserved_rows_are_the_only_binding_less_pending_rows`
  - `capabilities::tests::raster_export_bits_is_an_integer`
  - `policy::tests::protection_rows_need_consent_in_the_manifest`
- `docs/adr/0012-capability-registry-and-operation-contract.md`: one appended block,
  **Amended 2026-10-14 (#519)**, covering:
  - the consent sentence for the effect table;
  - why `bits` keeps version 1;
  - `RESERVED` and what `pending-adapter` now means;
  - the inspection check, which is documented as a heuristic;
  - #496's names superseding the #321 summary names;
  - the `--events` ordering contract.

## Verification

From `engine/`:

| Command | Result |
|---|---|
| `cargo fmt --all --check` | clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo run -p carto-session --example capabilities -- --check` | up to date: 201 operations (implemented 24, pending-adapter 148, host-only 22, unavailable 7) |
| `cargo test -p carto-session -p carto-ffi -p carto-cli -- capabilit` | all pass |
| `cargo test -p carto-session policy` | all pass |
| `cargo test -p carto-session --lib -- protection_rows reserved_rows raster_export_bits` | 4 passed |
| `CARTO_REQUIRE_GPU=1 cargo test --workspace` | 1510 passed, 0 failed |

The CLI smoke render was not run. The shared disk filled to 100 % while it was building,
and this worktree's build directory had to be deleted. Nothing in this change reaches
rendering or export: it touches manifest data, validation rules and tests only.
`scripts/local-ci.sh` runs the smoke renders and export before merge.

## Native check

None. Nothing in `app/` or `carto-ffi` changed. Swift's `CapabilityManifest` decodes
`prerequisites` as `[String]` and integer arguments through `SchemaBridge`.
`host.terrain_authoring.set` stays host-only, so `invoke` answers `unavailable`. Its consent
prerequisite is therefore enforced in the manifest and policy only, and is not demonstrated
in the app. The approval sheet for `layer.lock.set` (#322/#504) is unchanged.

## Decisions

- `PROTECTION_ROWS` remains the pinned list. No new effect class or reason code was added.
- `bits` keeps `version: 1`. The row is pending with no handler, so the type correction
  breaks no caller.
- `edited_state_has_inspection_rows` and `INSPECTED_BY` are unchanged. ADR 0012 now
  documents the check as a heuristic, as allowed by the issue's either/or task.

## Deferred

- The 8/16 range check on `bits` (`validation_error` `range` at `/bits`) goes with the
  `export.raster.run` handler in #506.
