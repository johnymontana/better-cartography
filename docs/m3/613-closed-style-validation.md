# #613 Closed full-style validation and raster parity

`layer.style.set`, its change-set preparer and native `Session::set_style_json`
now use `prepare_vector_style_document`. It finds and unlocks the vector target,
then calls the existing closed-document validator used by style patches before
preparing the existing undoable style command. Full edits can no longer silently
discard unknown fields during serde decoding. No Swift style logic, schema types
or capability rows changed.

Unknown members return `validation_error`, code `unknown_field`, at
`/style/<field>`. Change-set diagnostics prefix the same leaf with
`/steps/<index>/arguments`. Native JSON edits return the same engine validation
problem through `SessionError::Validation`; the FFI wrapper retains its existing
message-only error interface. Invalid JSON syntax retains the style parse error.
Valid JSON with an invalid shape now reports the shared schema diagnostic rather
than the old serde `invalid style JSON` prefix.

The vector-specific step preparer no longer enters the generic vector/raster
JSON preparer. A raster target is refused before any raster metadata read:
`prerequisite.vector_layer`, scoped to `layer.style.set` for a direct call and
to the enclosing `agent.changeset.begin` for a wrapped step. The latter scope is
the existing change-set contract. Legitimate raster edits still use
`prepare_style_json` and the raster source snapshot's band/metadata validation.

## Regression coverage

- Eleven unknown member locations run through full set, patch, native session
  JSON and a change-set: root, rule, symbol, fill-only fields, a SQL expression,
  gradient, gradient kind, gradient stop, nested marker stroke and label halo.
  Each route reports the same leaf and preserves project, revision, undo label,
  change events and change-set ledger.
- The existing complex style and every fitted library preset remain accepted;
  equivalent native/full edits remain no-ops.
- Missing and locked target checks precede document checks; malformed JSON on an
  unlocked target retains its parse error.
- A raster layer whose source file has been deleted still gets the vector-layer
  refusal through direct and step routes, proving those routes do not read raster
  metadata. A real raster style selecting band 2 of a one-band source is refused
  by native, direct and step routes without mutation.
- A separate `carto-ffi` regression sends six nested unknown fields through the
  native `Engine::set_style` wrapper and structured invoke, checking refusal and
  unchanged project/revision.

## Local verification

From an immutable seeded cache on base `d8cd931`, with `CARGO_INCREMENTAL=0`:

- `cargo fmt --all --check`: passed.
- `cargo clippy --workspace --all-targets -- -D warnings`: passed.
- `CARTO_REQUIRE_GPU=1 cargo test -p carto-session full_validation_tests`: 5 passed.
- `CARTO_REQUIRE_GPU=1 cargo test -p carto-ffi style_validation_tests`: 1 passed.
- `CARTO_REQUIRE_GPU=1 cargo test --workspace`: 1,711 passed, 0 failed, 8 ignored.
- `cargo run -p carto-core --example schemas -- --check` and
  `cargo run -p carto-session --example capabilities -- --check`: up to date.
- Local-only agent and deployment-target guards: passed.

The merge remains gated on local CI for the current merge tree, including
benchmarks, CLI smokes and fresh app bindings/build. These Rust-only changes use
the existing native JSON entry point; no new GUI action is introduced.
