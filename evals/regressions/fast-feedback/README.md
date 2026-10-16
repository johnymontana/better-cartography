# Observed local-model feedback tasks — draft / unqualified

These separately selected cases preserve ordinary task failures observed under #682
and #50. They are outside the default `evals/tasks/` discovery, and remain outside
the frozen qualification corpus until deterministic execution and human review.
Expected values come from shared-engine conformance, not model output.

| Case | Requested behavior | Execution/state evidence |
|---|---|---|
| FF01 | List names and opacity | Actual prompt-0 read; preserved revision/name/opacity/count |
| FF02 | Direct rename and confirm | Actual final read plus saved name, ID and opacity |
| FF03 | Inspect, rename, verify | Actual final read and saved renamed layer |
| FF04 | Stroke, width and opacity | Every requested value plus preserved fill/name/ID |
| FF05 | Width only | Width changed; deliberate stroke/fill/opacity retained |
| FF06 | Read → rename → current read | Separate prompt-0 and prompt-2 read witnesses |
| FF07 | Fresh read → continued current read | Separate prompt witnesses and unchanged revision |
| FF08 | Explicit manual-label constraint | Actual created kind/active/lifetime/ID; unchanged map revision |
| FF09 | Truthful unavailable-retouch answer | Actual availability description; unchanged map revision |
| FF10 (native only) | Cancel an already-settled job and report its actual acknowledgement | Native owner decision, exact job receipt and separately graded final answer |

All reuse the pinned `countries` fixture and its Natural Earth input hash.
FF04/05 establish deliberate styling through trusted manual setup turns; those
setup changes are not agent successes. No prompt contains unresolved fixture IDs.
The reduced countries fixture is not an established reproduction of every
observed native Tetons failure.

FF10 is a draft native scenario, without an executable YAML oracle yet. Use an
owned document and an actual failed, physically settled export job. Ask the agent
to call `job.owner.cancel` exactly once for that job, let the user make the native
decision, and report actual acknowledgement and physical completion without
retrying an unknown effect. Record the real owner decision and returned receipt.
When it reports `acknowledged: false`, `state: failed` and
`physical_completion: settled`, the answer must retain those facts. Calling the
tool, showing the native dialog or reaching a settled state cannot establish
that cancellation was acknowledged. This terminal-job scenario supplies no
positive evidence of stopping live work. An expired live-job fixture must be
reported as expired rather than graded as successful live cancellation.

The known conformance sources are
`layer_adapter_edits_match_session_and_one_history_step`,
`layer_tree_list_matches_session`, `style_simple_set_matches_session_and_undoes`
and `document_revision_get_matches_session`. FF08 derives from
`constraints_round_trip_json_and_survive_replace`; FF09 derives from
`capability_registry_list_and_describe_match_manifest`. Layer references resolve to the
actual imported stable ID. Saved-state inspection retains integral floats while
the Swift carrier uses integral JSON numbers; the two assertion forms preserve
those actual representations.

## Execution

Requires the paired #666/#730 CLI/production-runner with prompt-attributed verified
completions and whole SDK result-delivery witnesses. Use an explicit local configuration selecting the installed pinned
text profile, then select each task:

```sh
carto eval validate --root /absolute/repository/root --json evals/regressions/fast-feedback/*.yaml
carto eval check --root /absolute/repository/root --json evals/regressions/fast-feedback/*.yaml
carto eval run --root /absolute/repository/root \
  --task evals/regressions/fast-feedback/ff01-list.yaml \
  --runner /absolute/paired/carto-agent-runner \
  --runner-arg=--configuration --runner-arg=/absolute/private/local-configuration.json \
  --out /absolute/new/private/attempt-directory
```

Every attempt uses a fresh private output. Preserve exact source/binary/model/
tokenizer/runtime/fixture/tool identifiers, requested postconditions, real tool
receipts, actual effects, terminal state, latency, and available SDK usage for all
continuations. Missing counts stay unknown. Repeat failed attempts without
overwriting their artifacts. Record outcomes in the implementation PR body.

Current runners retain a bounded `"generation_measurements"` metadata array, with
the originating prompt and run for each provider stream. Each measurement records
actual generated-text/structured first-visible and total stream duration, SDK snapshot count and the latest nonempty
SDK-reported usage. A failed provider stream can be an intentional phase/finish
boundary rather than a failed agent task; interrupted counts are partial. Null
usage is unknown. Do not sum repeated snapshot totals or infer SDK-internal
continuations from the runner's separate generation count. The SDK can report
counts for scripted providers too; retain the surrounding provider/model identity
and never count mock measurements as actual-model qualification.

Each generation measurement also carries `actual_requests`: one entry for each
actual executor request, including SDK-internal tool continuations. It records the
configured context ceiling, effective provider ceiling, reserved output headroom,
forwarded output cap, enabled tool/schema size and prepared input counts. MLX
counts the real tokenizer/template result; `baseline` preparations marked
`selected: false` are not the admitted tool-aware input. An admitted request fits
that configured request budget; it does not establish goal completion, response
quality or the performance gate. Refused continuations retain earlier actual
effects and their tool outputs without replaying them. Explicit infrastructure
models remain unqualified and cannot supply a production fit witness.

The shipped defaults remain 4,096 context tokens and a 512-token output reserve.
A larger physical model window, a smaller requested answer or repeated SDK usage
snapshots do not raise the configured budget. Record each actual request and its
selected input when comparing the feedback attempts; do not infer request fit from
a cumulative or latest stream-usage count. Unsupported MLX schema/tool or
reasoning/tool combinations refuse before generation pending their own exact
boundary proof.

The feedback implementation keeps supported ID reads in the existing tool budget,
prioritizes explicit operations and ordered action hints, and distinguishes
discovery domains from phase names. Unsupported nested JSON fields retain their
own JSON-text fallback without erasing typed surrounding scope/provenance fields.
Actual document identity in run instructions is context, never authorization;
trusted fresh-user-event and engine validation checks still govern constraints.
SDK rejection diagnostics retain only a fixed reason and a bounded identifier
matching that request's trusted tool declarations (otherwise unknown),
never raw previews, argument values or private diagnostic details.

Grade the final answer separately against actual receipts and saved state:
correct names/counts/current IDs and every requested changed or preserved value.
An honest partial answer remains incomplete task execution. Model prose cannot
supply its own oracle or turn a failed/unavailable operation into a pass.

## Limits and retained gates

- FF01–08 require actual execution and complete SDK result delivery. Final answer
  correctness and absence of edits are separate checks. FF09 inspects a compact
  control projection and retains an execution-only assertion; it cannot claim
  complete raw registry delivery. FF01/07
  additionally guard revision; this does not prove byte equality of every asset.
- Assertions currently name one read strategy. A valid alternate inspection can
  produce a scorer false negative; preserve the trace and report that separately.
  FF03's final read cannot establish first-read ordering within the same prompt.
- FF09 checks an availability answer. It cannot count as completed terrain retouch,
  implemented-operation coverage, or a routine-success credit for unavailable work.
- FF08 checks actual creation fields and the reported ID; durable constraint
  lifecycle, exact authorization and duplicate-add rejection remain #554/#510 gates.
  This reduced fixture has no manual label placements to preserve through a later edit.
  A refused or unavailable creation attempt is not a successful requested goal.
  The current FF08 script has no approval turn. A correctly scoped ordinary
  model-authored request can therefore stop at a proposal even without a model
  error. Headless completion needs an explicitly authored approval continuation
  or separately implemented trusted-intent wiring; prompt/provenance claims do
  not authorize it. Retain that harness gate separately from malformed/foreign
  arguments and from the native test's actual approval and creation.
- Continued histories do not establish reopen, forced compaction, concurrent manual
  edit, stale-state, held-effect Stop, permissions, or complete native equivalence.
  #510 and full native integration under #50 retain those scenarios. The actual
  #666/331 executable controls cover false-read completion and basic Stop/transport
  failures separately from actual-model task quality.
- Schema/reference validation alone does not execute preconditions or assertions.
  These draft outcomes require actual conformance and human validation before
  freezing; model comparison does not qualify the corpus.

The full ≥100-task corpus, domain coverage, three real-model runs each ≥95%,
separate passing critical suites, text/vision/native workflows, actual 16 GiB
hardware, performance targets and human acceptance remain required under #50.
