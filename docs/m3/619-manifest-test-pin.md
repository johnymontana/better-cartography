# #619 — manifest bridge fixture pin and linked-engine identity

## Root cause

The approved #594/#600/#601 train adds `recipe` to `agent.eval_task.check` in
#594. That optional argument uses `eval-fixture.schema.json`; the recipe's invoke
step permits arbitrary JSON arguments. The bridge therefore represents it as JSON
text, just as it already represents `agent.eval_fixture.run recipe`. The exact
non-object fallback pin omitted the new argument.

Both retained local-CI logs show only this extra fallback:
`agent.eval_task.check recipe`. The concurrent and serial jobs failed identically.
Fresh release bindings reproduce the Xcode failure. Removing just the new pin in
the corrected test also reproduces the same failure under direct `swift test`.

The Swift fixture does not load a JSON resource for its tools. It calls
`Engine.capabilitiesJson()`, which serializes the compiled Rust capability registry.
The earlier direct Swift run's reported 12 fallbacks differ from the train's 20;
it cannot have exercised the same engine manifest. A stale linked engine can pass
the older pin despite source changes.

CI's schema examples use `--check`, and the committed-manifest Rust unit test only
reads its files. Neither writes a shared schema, so there is no writer to serialize
against the app job.

## Change

- Add `agent.eval_task.check recipe` to the exact sorted fallback pin. No wildcard,
  subset check, automatic acceptance or weakening of the existing pin is introduced.
- Read the committed manifest once from this test source's checkout, using
  `#filePath`, and compare its full structural JSON with the linked engine's manifest.
  The comparison ignores JSON formatting and object-key order, while retaining every
  row, argument, binding and availability field.
- Fail with the fixture path and a rebuild diagnostic on a mismatch. This guard is
  also inside the fallback test, so filtering to that one test cannot bypass it.
- Build the fallback catalog and free-form-object set from the same engine instance
  and captured manifest. The manifest remains engine-owned.

## Verification

Diagnostic checkout starts at main `8cc37c1` and merges approved heads, in order:
`21c6fdc` (#594), `068c3cc` (#600), `f19b3d1` (#601). The isolated train's original
merge is `44e198dd2945f0f5196e6f346a464c7810fe3496`.

- `scripts/build-engine.sh release`: passed, including terrain-kernel payload check.
- Fresh-engine Xcode manifest suite before the fix: failed only on the missing recipe
  fallback, with the exact array difference above.
- Direct Swift missing-pin negative control: failed only on that same array difference.
- Corrected direct Swift manifest suite: all four tests passed, including the filtered
  fallback test and dedicated linked-engine identity test.
- Xcode `-only-testing:CartoAgentTests/ManifestFixtureTests -test-iterations 10
  -test-repetition-relaunch-enabled YES`: ten relaunched suite runs passed and the
  command ended `TEST SUCCEEDED`. Xcode 27 also applies the iteration count within
  each Swift test; every recorded fallback assertion passed.
- Same-row-count stale-manifest negative control: temporarily changed only the eval
  row's summary in the isolated checkout's fixture, ran the already-built filtered
  fallback test, and observed the rebuild diagnostic before any fallback was built.
  The fixture was restored byte-for-byte; all four Swift tests passed again.
- `cargo fmt --all --check`: passed.
- `cargo clippy --workspace --all-targets -- -D warnings`: passed.
- `cargo test --workspace`: 1,621 passed, zero failed, eight existing ignores across
  70 result summaries. Fetched-data tests retain their documented absent-fixture skips.
- `git diff --check`: passed; the negative controls leave no manifest changes.

These checks validate the isolated integrated tree. The separate #619 PR is stacked
on #594, because its pin requires that argument to exist; #601 independently owns
the terrain-sources pin. Gate the final order `594 600 601 <619-PR>` through
`scripts/local-ci.sh` on current main before merging, then verify main's tree against
the receipt. The root orchestrator posts that exact-current-base receipt separately.

## Native check

This changes test code only. It has no app interaction path or new native click-through
requirement. The Xcode-hosted tests exercise the packaged engine without launching
the app. The Models-window and terrain native checks remain with their owning issues.
