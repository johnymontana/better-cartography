# #682 guided MLX tool-call candidate — execution pending

This source candidate follows [checkpoint 17](682-actual-checkpoint17.md), whose
ordinary rename and initial read failed with malformed model tool syntax while
the actual inputs fit. The generic plan JSON example did not establish a rename
benefit and is removed. Earlier attempts, successes and failures remain recorded
without rescoring. No actual-model improvement, native acceptance, full CI or
milestone qualification is established by this candidate.

## Bounded production change

After acquiring and checking the selected text-model lease, `AgentRunner` selects
the existing `GenerationOptions.toolCallingMode.required` only for MLX identities
with enabled tools. System requests retain their default mode and natural-answer
instructions. The 4096-token context, 512-token output reserve, actual SDK input
admission, local model selection and immutable tool window are unchanged. The
existing pinned SDK performs guided generation; no parser repair, SDK patch,
fallback, package dependency or new protocol is introduced.

Required mode cannot produce natural response prose while tools are enabled.
Its initial instructions therefore ask the model to read current map facts, then
use the existing `finish` control with the answer in `summary` and outcome `done`.
Bounded recovery describes this observation completion option without choosing
a provider; each actual lease determines its current instructions and mode.
An observation needs no model plan or witnesses.
Control descriptions state this existing observation rule without contradicting
either provider's completion mode. The natural terminal-answer path remains
available. Planned effects still require plan admission, literal arguments,
current-read provenance, explicit finish witnesses and final verification.

`SessionRunner` refuses required tool generation before inference when the
provider lacks declared guided generation. Production MLX text providers already
declare guided generation and tool calling. Authorization, expected revisions,
locks, cancellation, document binding, effect admission, the monitor and ledger,
settlement checks and final current-read completion guards are unchanged. Guided
syntax never establishes that the chosen tool, literal values or answer are right.

## Pinned SDK source facts and limitations

The audited SDK is mlx-swift-lm 3.32.3, commit
`3b339ad6e3b3f44c8121ecff5131c7fd55e075e6`. Its existing
`MLXFoundationModels/ToolCalling/ToolCallingModeResolution.swift` maps a nil mode
to native allowed behavior. Required mode instead uses the output constraint in
`MLXFoundationModels/MLXLanguageModel.swift` and
`MLXFoundationModels/GuidedGeneration/SchemaConverter.swift`. These are source
facts, not measurements of this app or model:

- The grammar fixes an enabled tool name before its arguments and carries that
  tool's complete parameter schema. Nested definitions and recursive literal
  JSON, including the app's literal-null extension, remain subject to the existing
  strict plan and engine validators. Grammar support is not semantic validation.
- Required guided sampling is always greedy. It does not use the allowed-mode
  sampling implementation.
- The SDK's completion-reserve estimator does not handle the envelope's tool-name
  `const` schema and falls back to 64. Required mode consequently supplies a hard
  closing reserve of 512. At the unchanged output maximum of 512, hard closing
  bias can apply from token zero and distort tool choices or argument values.
  This experiment does not increase budgets or patch that SDK behavior.
- The current MLX provider declares no reasoning, so the required path is one
  phase. Its loop counts and caps sampled and fast-forward tokens. A future
  reasoning-provider path has different reserve behavior and is not qualified here.
- Budget exhaustion is caught as incomplete-output metadata. Malformed guided
  buffers can return without a tool event or response text, rather than throwing
  the allowed-mode typed rejection. The app must still fail or use its existing
  bounded recovery when actual reads or explicit completion are absent. A
  successful SDK handle alone is not a successful user request.
- Cancellation is checked per outer generation iteration and before emitting a
  tool call, with GPU synchronization before cancellation propagates. Prompt
  prefill and a fast-forward batch do not have internal checks. Physical Stop
  latency and absence of late effects still require controlled actual execution.

## Added regressions and pending execution

`GuidedToolModeTests` exercises production `AgentRunner`, actual SDK requests and
a real Engine with scripted model output. It captures first and internal request
mode/output options, the same enabled definitions and the paired current read.
The MLX-identity case reads actual layer names and explicitly finishes without a
plan or witnesses; the System-identity case retains natural text completion.
Both retain the engine revision and layer names and record no effects. A public
provider failure test verifies that required mode without guided capability
reaches neither the executor nor tools.

These scripted executors do not run MLX's guided sampler. Existing protocol
fakes also carry MLX identities, so their old natural-answer tests characterize
framework behavior; they cannot qualify actual required-mode generation. Existing
schema-only, empty-answer, missing-read, failed-read, Stop, manual-revision,
document-replacement and frozen-plan regressions remain required. Complete-input
and internal-request tests must retain their existing thresholds.

No build or test has run at this source checkpoint. The next actual cases are
fresh listing, a read followed by a current-read continuation, and direct rename,
then repeated inspect/edit/verify and appearance preservation if those improve.
Keep ordinary prompts, model pin, owned fixture and production limits unchanged.
Record every attempted request, achieved state, actual tool calls, available
input/output usage, latency and physical settlement. Separately test explicit
Stop through controlled production dispatch. A refusal or syntactically valid
wrong call remains a failed supported task.

## Design requirements and native verification

The consolidated [baseline v0.2](../design/baseline.md) and registry pin shell
requirements SH-03/SH-06 at
[`22210969de10183873343c42f7314fa442f64aed`](https://github.com/johnymontana/better-cartography/blob/22210969de10183873343c42f7314fa442f64aed/docs/design/reviews/699-shell-review.md)
and collaboration requirements COLLAB-002/004/006 at
[`776db5a9103bcd3ba92658ca899d9c6c1b81c788`](https://github.com/johnymontana/better-cartography/blob/776db5a9103bcd3ba92658ca899d9c6c1b81c788/docs/design/reviews/700-collaboration-review.md).
The candidate preserves document-bound context, factual completion and Stop,
manual edits, explicit permissions and retained history without new authority.
No shell interaction, draft owner, Undo routing or Escape rule changes. The
native-readiness review does not activate full scope; #507/#508 and #726/#727
retain their current contracts. There is no identified design conflict or
implementation-CI exception.

On an identified candidate build and owned document copy, use production Chat:

1. With the pinned installed MLX model, list the two layers, then request their
   current names in the same conversation. Check actual read receipts for each
   request and final answers. Repeat with System where available.
2. Rename one layer, inspect the final current name and actual edit/verification
   receipts, then focus the canvas and Undo/Redo. Check Chat text Undo separately.
   Save, close and reopen the document; verify the name and factual history with
   no replay or automatic continuation.
3. Repeat after manual appearance changes and during a newer manual revision.
   Verify unrelated properties survive and stale results do not complete edits.
4. Press explicit Stop while generation is active. Wait for physical settlement,
   inspect actual committed/pending/unknown outcomes, and verify no late effect
   or accepted completion appears. Do not infer rollback or Stop latency from a
   model sentence or the whole run duration.
5. Switch between two documents while a run is active, then close its original
   document. Preserve drafts and require the original binding for every delayed
   effect; a different active window cannot become its target.

All candidate native steps, actual-model results, normal review/current-main CI
and the actual 16 GB qualification remain pending.
