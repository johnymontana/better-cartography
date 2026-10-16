# Small everyday feedback set — UNEXECUTED / UNQUALIFIED

These seven draft tasks provide early feedback for observed #682 failures. They are
outside `evals/tasks/`, so the existing default task discovery does not select
them. They are not frozen qualification tasks, a replacement corpus or a reduced
pass threshold. Explicitly select each task; keep every attempted outcome and raw
artifact. No model/scenario run or task-success pass is claimed. The narrow
authoring check below records schema and fixture/reference checks only.

| Task | Requested behavior | Frozen state / actual-read checks |
|---|---|---|
| ff01 | List current layer name and opacity | Countries ID/name/opacity from an actual turn0 completion; revision1 before/after; saved name/opacity/count |
| ff02 | Direct rename and confirmation | Same ID, QA Countries, unchanged opacity and one layer; actual final list |
| ff03 | Inspect, rename, verify | Diagnostic Countries and actual final list; initial-read ordering remains a trace-review gap |
| ff04 | Stroke + width + opacity | All three requested values, preserved fill/name/ID; actual simple-style and layer-list results |
| ff05 | Width only | Width5, deliberate blue stroke, white fill and opacity0.6 preserved; actual final results |
| ff06 | Continued read → rename → current read | Original name/ID witnessed at prompt0, current name/same ID/opacity at prompt2; saved state |
| ff07 | Fresh read → current read in continued history | Separate actual name/ID witnesses at prompts0 and1; document revision 1 before/after; final name/count |

All cases reuse the existing `countries` recipe and its recorded Natural Earth
input hash. Polygon border stroke exercises the same shared simple-style width
behavior as the observed Rivers cases, with no new fixture machinery or geometry.
FF04/05 establish deliberate style/opacity using supported trusted Manual turns
before the first model prompt. These setup edits are not model successes or
verified agent-tool events. No prompt contains a `$layer:` placeholder; references
are resolved only in supported assertion/manual argument positions.

Expected values are derived from existing deterministic engine behavior:

- `layer_tree_list_matches_session` and
  `layer_adapter_edits_match_session_and_one_history_step` establish list/rename
  semantics, stable IDs, and exact shared-command state.
- `style_simple_get_matches_session`,
  `style_simple_set_matches_session_and_undoes` and
  `simple_style_edits_are_undoable_and_saved` establish simple-style reads,
  partial edits and saved-state behavior. The native/shared implementation leaves
  omitted simple-style properties unchanged; opacity is a separate property.
- `carto-core/src/style.rs` serializes Color as lowercase hex and SimpleStyle
  as `{fill,stroke,width}`. `registry::result_json` serializes through JSON text,
  preserving float32 opacity's short decimal rather than widening it to an
  expanded float64. Layer defaults use opacity1.0.
- Typed assertions compare JSON exactly. Native engine inspections retain
  integral floating values (`1.0`, `3.0`, `5.0`); the existing Swift JSONValue
  carrier decodes them as Int64 before Double, so actual verified archives use
  `1`, `3`, `5`. The expectations deliberately distinguish these existing
  representations. No expected value comes from a model response or its plan.

The existing recipe's project hash, input pin and these expected-state derivations
still need runtime checking and human review before freezing. Missing input,
changed fixture, unavailable adapter or failed assertion is not a passing task.

## Explicit invocation after review and runtime allocation

Requires #666's actual `verified_tool` and prompt-attributed v2 evaluator/runner
integration. Base `b8010812` alone does not supply those contracts. Never strip
assertions or turn indices to make an older build pass. #682's single-prompt v1
scoring compatibility mode does not qualify these turn-scoped cases.

With reviewed, built binaries in a coordinated runtime window, select these paths
explicitly (commands are plans, not executed receipts):

```sh
engine/target/debug/carto eval validate --root "$PWD" evals/regressions/fast-feedback/*.yaml
engine/target/debug/carto eval check --root "$PWD" evals/regressions/fast-feedback/*.yaml
engine/target/debug/carto eval run --root "$PWD" \
  --task evals/regressions/fast-feedback/ff01-list.yaml \
  --runner /absolute/path/to/the/paired/carto-agent-runner \
  --runner-arg=--configuration --runner-arg=/absolute/path/to/reviewed-local-configuration.json \
  --out /absolute/path/to/a/new/private/ff01-attempt01
```

Each attempt must use a fresh output directory. Repeat the explicit run selection
for each task with the exact reviewed provider configuration. A mock run is only
mechanism evidence; ordinary local-model task quality needs actual local inference.
Record exact binary/source/model/tokenizer/template/tool/skill/hardware identity,
actual continuation token use, requested postconditions, tool keys/results,
latency, edits and every failure. Do not count these tasks toward the frozen >=100
qualification corpus without separate human validation/freeze/coverage review.

## Honest assertion limits

- `verified_tool` checks a successful actual result, matching operation/argument
  subset and trusted prompt index. `engine` checks saved final state. Neither
  generated prose nor a correct unchanged fixture proves a requested read.
- Prompts use ordinary semantic requests, without naming implementation tools
  or coaching the discovery/verification path. The current assertions still name
  one actual inspection path, and the schema has no OR assertion for equivalent
  valid reads. Preserve the assertions and review alternative strategies in the
  actual trace; a scorer false negative from a valid read requires scorer
  authoring work, not an agent task-failure label. Do not change the prompts to
  hide discovery/orchestration failures, silently count a pass or claim these
  unqualified assertions cover every valid tool strategy.
- FF03 cannot assert both the first and last same-operation result within one
  prompt: #666 selects the latest matching attempt. Its final-state/read checks
  do not establish initial-read count or temporal ordering. Preserve trace review
  for that part. FF06 and FF07 separate read evidence by scripted prompt.
- FF06 uses supported continuationTranscript → start(history:) within one task;
  separate tasks have fresh processes/conversations/fixtures. It proves neither
  restore/reopen, forced compaction, preserved transcript contents nor absence
  of duplicate calls. No unsupported history/prose/order/negative-count assertion
  is invented, and no Stop → fresh-run sequence is scripted.
- `read_only`/`read_only_turns` require actual inspection evidence; they do not
  reject mutations. FF01 and FF07 separately assert project revision 1 before
  and after the task. The countries recipe starts at revision 0 in default EPSG:3857;
  setting that same CRS is a no-op, and its single import/view publication is
  one transaction. `document_revision_get_matches_session`, the shared fixture
  generator and History's monotonic commit contract derive this literal baseline.
  A committed edit, Undo or Redo changes that revision. This bounded guard is not
  a byte comparison of packages/assets or proof against unrevisioned integrity
  defects and external effects; wider preservation gates remain separate.
- #730 still owns faithful model-visible delivery and final-answer truthfulness.
  Passing native state/verified archive assertions alone does not establish that
  the model received all data or answered correctly. Read-only FF01 is explicitly
  marked; FF07 is read-only at both prompts, and mixed FF06 uses explicit read
  witnesses for both requested reads.
- Full style trees/unrelated layers, concurrent manual edits, Stop, stale-state
  replacement and permissions remain wider #510/#691 acceptance, not implied
  by these narrow cases. A safe failed/partial goal remains a failed goal.

Full >=100 tasks, domain coverage, three actual runs each >=95%, critical suites,
native/visual/human and actual16GB requirements remain unchanged. Owner-deferred
#527/#551/#591/#589/#609 are outside this work.

## Authoring check01 — still UNQUALIFIED

At task source `e4148cad6660aa313103c727116a60e52bc3cabe`, root explicitly selected
all six paths with the frozen #666 CLI SHA-256
`aa3c064868cd0e6991f0e65e2fb4611723e628efcd358676f7534a6b57ffe6be`.
Both `eval validate --json` and `eval check --json` exited0 with6/6 files and zero
reported problems. `--root` named the original repository to reuse its existing
pinned Natural Earth input/recipe; task paths explicitly named this worktree.
Check regenerated the deterministic fixture and resolved task references. It did
not run model/scenario turns, precondition/final-state oracles or answer scoring.

The small [receipt summary](../../../docs/m3/48-fast-feedback-authoring-check01.json)
retains source/CLI identity and hashes of the original receipt, validate output
and full resolved check output under `/private/tmp/m31-48-authoring-check01`.
Large resolved task bodies are not copied into the repository. This is authoring
feedback, not six successful agent tasks, frozen expectations or qualification.
All actual-model, #666 v2/#730 integration, human/oracle and full-corpus gates
remain pending as described above.

FF07's revision-preservation assertions were added after authoring source
`d5f8e148`; its separate receipt in `docs/m3/48-ff07-authoring-check01.json`
remains evidence for the original task SHA-256
`e3d15a5a9d65ba42b27114de5705cc0140bf2fa163cbfcbebe02727839f8cc12`.
It does not validate the changed task. Fresh schema/fixture checks, actual
precondition/postcondition execution and model/oracle qualification are pending.
