# #327 Style and label capability adapters

Style editing and feature-level label control through the capability registry
(`Session::invoke`, ADR 0012), with no Swift style logic. Rust only, apart from two Swift
test expectations. Contract: the "#327" block of the round-7 contracts and the ADR 0012
amendment "Amended 2026-10-14 (#327)".

## What shipped

| Area | Change |
|---|---|
| Rows (`capabilities/style.rs`, `label.rs`, `layer.rs`) | The 19 `pending("#327")` rows are `implemented` with the same ids, arguments and versions: `style.simple.get`/`set`, `style.sql.check`, `style.sql_helper.list`, `style.preset.list`/`apply`, `style.ramp.list`, `style.swatch.list`, `style.symbol_default.get`, `style.raster.get`/`set`, `layer.style.get`/`set`, `label.override.list`/`set`/`remove`, `label.layer_overrides.remove`, `label.placed.list`, `label.anchor.get`. `layer.style.set` now says it takes a vector style only (the `style` argument is schema-validated as `VectorStyle`; a raster layer is `denied prerequisite.vector_layer` and uses `style.raster.set`) and gains the `vector_layer` prerequisite. Rows without a CLI subcommand bind `capability invoke`. |
| New rows | `layer.style.set_patch` (action, reversible edit) and `view.feature.query` (inspect). 21 rows owned by #327 are implemented; none is pending. #731 later adds `label.simple.get`/`set` (layer-wide label size, colour and halo width; a `/style` change-set and proposal step after `layer.style.set_patch`), owned by #731. |
| Handlers | `capabilities/adapters/style.rs` and `adapters/label.rs` (`HANDLERS`, appended to `adapters::LISTS`). Each handler reads every declared argument and makes one `Session` call; edits run `prepare_<name>` and then record the command, so a refused edit mutates nothing. |
| Session (`lib.rs`) | `prepare_simple_style`, `prepare_style_preset`, `prepare_raster_style`, `prepare_clear_label_overrides`, `prepare_style_patch` (all `-> Result<Option<Box<dyn Command>>, SessionError>`); `set_simple_style`, `apply_style_preset`, `set_raster_style` and `clear_label_overrides` now delegate to them. `canvas_frame_drawn()`. `features_at(layer_ids, FeatureProbe, limit) -> FeatureHits` next to `features_extent`. `SessionError::Validation(Vec<ValidationProblem>)` carries engine-side problems at their pointers (an unknown preset: `missing_target` at `/preset_id`). |
| Style patch (`style_patch.rs`) | `StylePatchOp {op: replace\|add\|remove, path, value?}` (`deny_unknown_fields`), `apply_style_patch(current, ops)`: RFC 6901 pointers, `add` into an object member or an array index (`-` appends), `replace`/`remove` of a missing value refused at `/patch/<i>/path`; `"value": null` is a value (RFC 6902), told apart from an absent one; the patched document is validated against `schemas/style.schema.json`, then against the same schema with every object closed (`unevaluatedProperties: false`, the `$defs` a tagged branch extends left open and the branches closed instead) so a member serde would drop silently is `unknown_field` at its pointer, whether misspelt or of another kind of value (`width` on a fill, `spacing` on a rule), then as `VectorStyle` + `validate_with_path()` (`style_patch::validate_style_document`). Schema file `schemas/style-patch.schema.json` (`$defs/StylePatchOp`), the 6th file of `capabilities::files()`. |
| Hit-test (`carto-data/src/table.rs`, `feature_hits.rs`) | `Database::features_at(table, geometry_column, probe, source_crs, target_crs, limit)`: geometry reprojected to the map CRS as `features_extent` does, `ST_DWithin(g, ST_Point(?, ?), ?)` for a point, `ST_Intersects(g, ST_MakeEnvelope(?, ?, ?, ?))` for a rectangle, `ORDER BY rowid LIMIT ?` (limit + 1 sets `truncated`), probe and limit bound as parameters. Only rows near the probe are reprojected: the probe's rectangle, padded, is mapped into the layer's CRS by `layer_window` (as a render maps its view) and a materialized CTE selects `ST_Intersects(geom, <constant envelope>)` through the table's R-tree index (the test checks the plan says `RTREE_INDEX_SCAN`); a probe that cannot be mapped (beyond the projection's valid area) reads the whole table, as a render does. `carto_data::FeatureProbe` is re-exported as `carto_session::FeatureProbe`; `FeatureHits`/`FeatureRef` are Serialize + JsonSchema. |
| Validation contract (`registry.rs`, `invoke.rs`) | `registry::schema_problems` is the one mapping from JSON Schema errors to problems, used by every row's argument validation and by the style patch. New: a value matching no branch of a `oneOf`/`anyOf` is reported inside the branch it was meant for. Branches for another JSON type (an `Option`'s `null`, an expression's number or string beside its `{sql}` object) are left out; of a tagged union, the branch whose `"type"` tag the value carries is kept (`/style/rules/0/symbol/layers/1/width`, a label's `/halo/width`, `/placement/offset`, a marker's `/stroke/width`, `/color/sql`). With no single branch left it is `type` at the value itself, worded as a missing or unknown tag only when every remaining branch constrains `/type` (an untagged symbol layer: `/style/rules/<r>/symbol/layers/<i>`, code `type`). Before, such a value was `format` at the union. `outcome_of_error` maps `SessionError::Validation` to its problems and `SessionError::Style` to `type` (no style) or `range` at `/style`; semantic vector validation uses `SessionError::Validation` with the actual field pointer. |
| Change-sets (`changeset.rs`) | `STEP_ROWS`/`STEP_PREPARERS` gain, at the end, `style.simple.set`, `style.raster.set`, `style.preset.apply`, `label.layer_overrides.remove`, `layer.style.set_patch`. Paths `/style` (whole style JSON), `/raster_style` (RasterStyle JSON), `/labels` (`{"<feature_id>": LabelOverride}`); `current_value` reads the two new ones. `inverse` returns `Vec<(row, args)>`; `/labels` reverts as one `label.override.set` per recorded override. A step whose preparer reports problems (`SessionError::Validation`/`Style`) is refused at `begin` with them at `/steps/<i>/arguments<pointer>`. `agent.changeset.begin`'s summary lists the five rows. |
| `carto-core` | `SimpleStyle` derives `Serialize` as `{"fill", "stroke", "width"}`. |
| Swift | `ManifestFixtureTests.pinnedRefusals` gains `layer.style.set_patch patch` (the free-form `value`; inserted in sorted order, which the test compares). `UnionNormalizationTests.aStylePlacementNullOffsetIsStripped` expected `unavailable` from the then-pending `layer.style.set`; with the row implemented the blank engine answers `validation_error` `missing_target`, which the test now expects (the assertion on what reached the engine is unchanged). |
| Tests that used #327 rows as their pending example | `adapters/eval.rs`, `eval.rs` and `carto-cli/tests/eval.rs` now use `view.feature_extent.get` / `layer.opacity.set` (pending, #326). `evals/tasks/001-import-and-style.yaml`'s comment says the style assertion now waits only on `$layer:` references (#545). |

## Outcomes

| Case | Outcome |
|---|---|
| Inspection | `success` with exactly what the `Session` call serializes (`result_json`); `layer.style.get` is `Session::style_json` parsed (vector or raster). |
| Edit that changes something | `success`, `result: true`, one undo step, one change event. |
| Edit that changes nothing | `unchanged`. |
| `style.simple.set` without fill, stroke or width | `validation_error` `missing_required` at `""`; negative or non-finite width `range` at `/width`. |
| Untagged symbol layer (`layer.style.set`, `layer.style.set_patch`) | `validation_error` `type` at `/style/rules/<r>/symbol/layers/<i>`. |
| Wrong field inside a tagged layer | `validation_error` at that field (`/style/rules/0/symbol/layers/1/width`). |
| Unknown field added by a patch, or one of another kind (`width` on a fill) | `validation_error` `unknown_field` at its pointer. |
| Bad value inside an optional or SQL-able field (`halo.width: "x"`, `color: {"sqll": …}`) | `validation_error` at the leaf (`…/halo/width` `type`, `…/color/sql` `missing_required`). |
| `"value": null` on `replace`/`add` | applied (a nullable field such as `filter` becomes null); on `remove`, `unknown_field` at `/patch/<i>/value`. |
| Vector style semantic validation refuses (negative width, bad gradient) | `validation_error` `range` at `/style<pointer>`; raster metadata errors keep their existing contract. |
| Patch op problem | `validation_error` at `/patch/<i>/path` (`missing_target`, `range`, `format`, `type`) or `/patch/<i>/value`. |
| Unknown preset | `validation_error` `missing_target` at `/preset_id` (after the layer is found and unlocked). |
| Stale `layer_id` | `validation_error` `missing_target` at `/layer_id` (`/layer_ids/<i>` for the query). |
| Locked layer (or locked group) | `denied` `prerequisite.unlocked`. |
| Vector row on a raster layer / raster row on a vector layer / group in `layer_ids` | `denied` `prerequisite.vector_layer` / `prerequisite.raster_layer`. |
| `label.placed.list` before a canvas frame | `success`, `[]`. |
| `label.anchor.get` before a canvas frame | `denied` `prerequisite.metal_device`. |
| `view.feature.query` without exactly one of point/rect | `validation_error` `missing_required` at `/point`; `limit` outside 1–1000 `range` at `/limit`; negative tolerance `range` at `/tolerance`; inverted rect `range` at `/rect`. |

In every refused case nothing commits and the revision is unchanged (tested per row in
`style_edits_refuse_stale_and_locked_layers` and `layer_style_set_patch_refuses_before_mutation`).
A stale layer comes first, then a locked one, then the arguments' own problems: an unknown
preset or an invalid patch on a stale or locked layer is `missing_target` at `/layer_id` or
`denied prerequisite.unlocked` (`prepare_style`, `prepare_style_preset` and
`prepare_style_patch` check the layer and its lock before the style).

## Tests (named by the rows)

`capabilities/adapters/style/tests.rs`: `style_simple_get_matches_session`,
`style_simple_set_matches_session_and_undoes`, `style_sql_check_matches_session`,
`style_library_lists_match_session`,
`style_preset_apply_matches_session_and_refuses_unknown_presets`,
`style_symbol_default_get_matches_session`, `style_raster_get_and_set_match_session`,
`layer_style_get_matches_style_json` (the complex style round-trips agent → session →
agent `unchanged`), `layer_style_set_refuses_untagged_symbol_layers_at_their_pointer`
(the engine contract #588's Swift fix must meet), `layer_style_set_patch_changes_only_what_it_names`
(one stroke width: every other pointer equal, the style text byte-equal but the one
number, label overrides and the twin layer untouched, one undo step),
`layer_style_set_patch_refuses_before_mutation`, `style_edits_refuse_stale_and_locked_layers`,
`style_and_label_step_rows_commit_and_revert` (begin/commit/revert through each new step
row; reverting `label.layer_overrides.remove` restores all three overrides).
`capabilities/adapters/label/tests.rs`: `label_override_list_matches_session`,
`label_override_set_and_remove_match_session` (move, hide and reset by feature id against
the app's `Session` calls, each undoable), `label_layer_overrides_remove_matches_session`,
`label_placed_and_anchor_need_a_drawn_frame`, `view_feature_query_finds_features_in_tree_order`.
`style_patch.rs`: `replace_add_and_remove_follow_rfc_6901`,
`operation_problems_point_into_the_patch`, `document_problems_point_into_the_style`,
`a_null_value_is_a_value`, `nested_problems_are_at_the_leaf` (bad halo width, bad
placement offset, bad marker-stroke width, misspelt `sql`, unknown placement kind),
`a_field_of_another_kind_is_not_dropped` (and every default symbol layer and every preset
still passes the closed schema), `the_schema_file_holds_the_op`. `lib.rs`: `features_at_finds_the_square_by_point_and_rect`.
`carto-data`: `features_at_finds_points_and_rectangles_in_rowid_order` (also the probe's
edge and tolerance against the window, and `RTREE_INDEX_SCAN` in the plan in EPSG:4326,
3857 and 8857).

The fixture `session_with_complex_styles()` (in `adapters/style/tests.rs`) has two layers
named "Places", three rules (SQL filters, a SQL fill colour and stroke width, a gradient
fill, a marker with an outline, a label with a halo), three label overrides each (moved,
turned and reworded, hidden), the second layer locked.

## Verification (2026-10-14, M3 Max, macOS 27.0.1, Xcode 27.0)

From `engine/`:

- `cargo fmt --all --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test -p carto-session --lib capabilities`: 73 passed.
- `cargo test -p carto-data features_at`: 1 passed.
- `cargo test --workspace`: 1573 passed, 0 failed, 8 ignored (review fix 1: 1582 passed,
  0 failed, 8 ignored) (Metal present: no GPU skips,
  so `placed_labels_and_anchors_come_from_the_last_canvas_frame` ran on the GPU).
- `make schemas`, then `git diff --exit-code schemas/` after committing: clean;
  `cargo run -p carto-session --example capabilities -- --check` and
  `cargo run -p carto-core --example schemas -- --check`: up to date.
- `carto capability list --state pending-adapter --json | jq '[.operations[] | select(.availability.owner=="#327")] | length'`: `0`
  (implemented rows owned by #327: 21).
- CLI smoke: `carto new /tmp/s327.bcarto`, `carto add` a one-square GeoJSON, then
  `carto capability invoke /tmp/s327.bcarto style.simple.set --args '{"layer_id":"…","width":2}'`
  → `success` revision 2; `… layer.style.set_patch --args '{"layer_id":"…","patch":[{"op":"replace","path":"/rules/0/symbol/layers/1/width","value":3}]}'`
  → `success` revision 3; an untagged layer in a patch → `validation_error`
  `/style/rules/0/symbol/layers/0` `type`; `carto style get` shows width 3.0;
  `view.feature.query` with a rect and a point → `[{layer_id, feature_id: 0}]`;
  `label.placed.list` → `[]`.
- Natural Earth smoke (EPSG:8857): `new`, `add` the 110m countries, `render`, `export`
  SVG; then a two-op patch (stroke width 2, colour `#b71c1c`) and `render` again: the PNG
  shows dark red 2 pt borders. `view.feature.query {"point": [230000, 5700000], "tolerance": 1000}`
  → feature 43, which `carto table --filter "rowid = 43"` shows is France.

From the repository root: `make bindings`, `make app` (`** BUILD SUCCEEDED **`),
`make app-test` (138 + 282 tests passed, `** TEST SUCCEEDED **`).

## Native check

None needed for this PR: the app's own style inspector and label tool are unchanged (they
call the same `Session` functions, now through the `prepare_<name>` split, which the
existing app tests and the engine tests above cover). The agent's use of these tools in
the app arrives with the chat surface (#45) and visual collaboration (#47).

## Deferred

- #588: the Swift `SchemaBridge` drops the `SymbolLayer` `"type"` tag, so a model cannot
  yet write a tagged symbol layer through guided generation. This PR pins the engine
  contract it must meet (an untagged layer is `type` at its pointer, never `failed`);
  the Swift fix is #588's.
- #47: visual use of these tools (choosing a feature on a rendered preview, label
  placement by eye) and the cartographer's review of the tools are later and human work.
- `label.placed.list`/`label.anchor.get` need a drawn Metal frame; without one they return
  `[]` / `denied prerequisite.metal_device`, and the drawn-frame path stays in
  `placed_labels_and_anchors_come_from_the_last_canvas_frame` (skipped without Metal,
  required by `CARTO_REQUIRE_GPU=1` in `make test`).
- `style.raster.set` reads raster metadata (file or network I/O) under the engine lock
  inside `invoke`, as `Session::set_raster_style` does today; it is not a job.
- `layer.style.set_patch` is a `layer` row, so the Swift phase router offers it in the
  document/data phase, not with the style phase's pinned defaults (`ToolPhase.swift`);
  adding it there is a Swift routing choice left to the agent-UI issues.
- Task 4 (honour `preserve_manual_labels` and `restrict_region` constraints; before/after
  values for proposals) is open and tracked in #602: the constraint store (#323) exists,
  but `label.layer_overrides.remove`, `label.override.set`/`remove` and the style rows do
  not read it yet, and refusing needs a reason code no ADR names. Style edits never touch
  label overrides (separate storage); the bulk removal is explicit, undoable and reverts as
  a change-set step, whose `before` is the diff today.
- Acceptance 3 (agent/session/native round-trips) is tracked in #603; it waits on #588.
  The engine half is `layer_style_get_matches_style_json`.
- `layer.style.set` (whole style) still validates against the open style schema, so a
  member of another kind there is dropped as before; the closed check is the patch's.

## Contract deviations

- `view.feature.query` with both `point` and `rect` is also `missing_required` at
  `/point` (the contract's "exactly one of point|rect (else …)"); a `tolerance` given with
  a `rect` is `format` at `/tolerance`.
- The `oneOf` mapping change applies to every row's argument validation, not only to
  style rows: a union value matching no branch was `format` at the union and is now
  reported inside its tagged branch, or `type` at the value.
- `layer.style.set` gains the `vector_layer` prerequisite (it already refused raster styles
  at the schema). The row keeps version 1: its arguments did not change.
- `ManifestFixtureTests.pinnedRefusals` takes the new entry in sorted position (the test
  compares a sorted list), not appended.
- `UnionNormalizationTests` changed one expectation (see above), beyond the one-line
  `pinnedRefusals` edit planned for app/.


## Takeover correction — 2026-10-14

The remaining blocking review finding was semantic validation at `/style` rather
than the failing field. `VectorStyle::validate_with_path` now runs the existing
semantic checks and carries each field's RFC 6901 pointer. `validate` and
`from_json` still produce their previous `StyleError::Invalid` messages.
The session maps the pointer to `range` at `/style<pointer>` for whole-style,
simple-style and patch edits; change-set preparation prefixes it with
`/steps/<i>/arguments`. Nested marker outlines, SQL expressions and individual
gradient/dash entries keep their nested field/index. Rule names may repeat;
indexes identify the field unambiguously.

Regression `semantic_style_problems_keep_field_pointers_on_every_surface` checks
19 failures across every symbol variant, whole-style and patch invoke, and both
change-set step kinds. Each refusal leaves project JSON, revision and change
events unchanged. `schema_and_style_problems_point_into_style` now expects the
negative stroke width at `/style/rules/0/symbol/layers/1/width`.

Task 4 (#602) still needs the constraint refusal/scope contract, including regional
semantics for a layer-wide style. Acceptance 3 (#603) still needs #588 and the
native round-trip. This PR references **Part of #327** so those open criteria are
not auto-closed. Neither a mock nor these engine checks claim native/human acceptance.

Takeover verification on macOS 27.0.1, main base `8cc37c1`:

- `cargo fmt --all --check`, strict workspace Clippy, core schema and capability
  manifest/schema generation checks passed.
- `CARTO_REQUIRE_GPU=1 cargo test --workspace`: 1584 passed, 0 failed, 8 existing ignored (including doctests); exit 0.
- The FFI diagnostic prefix was preserved after the workspace regression caught
  it; existing whole-style/patch assertions now expect the exact width pointer.
- Independent correctness review of this correction found no blocking issue.
- Exact-merge local CI and native/human acceptance remain separate orchestrator
  gates; no new native acceptance is asserted here.

Integration with the first train, base `3dfa909e` (tree
`46ba925f5d27765d3d0435be83c165144cdf9842`): both style and Terrain v1 handlers,
step rows/preparers, value paths and ADR amendments are retained. Compensation
iterates every inverse pair: terrain uses its exact pipeline/nullable-scale restore,
while other steps use their ordinary preparer. Existing terrain inverse regressions
now inspect their single pair in the inverse vector. The new mixed terrain/style/
bulk-label regression passed and proves one compensation transaction restores all
three values, including both actual imported feature overrides.

Final integrated verification: formatting, strict workspace Clippy, core schemas
and capability/schema checks passed; `CARTO_REQUIRE_GPU=1 cargo test --workspace`
completed with 1651 passed, 0 failed, 8 existing ignored (including doctests). No new native/human acceptance is claimed.
