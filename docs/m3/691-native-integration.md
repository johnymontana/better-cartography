# #691 — bounded native integration checkpoint 01

On October 15, 2026, production Chat completed three requested tasks in one
fresh-then-continued conversation using Apple's local System model: list the six
layers, rename the terrain layer, and read the layer tree again to verify the name.
Canvas-focused document Undo/Redo and Save → close → reopen also passed. This is
an initial integration slice; #691 remains open and Chat retains interactive-preview
scope.

[Structured evidence](691-native10-cycle01.json) preserves every prompt, requested
and achieved outcome, run ID, actual capability call/result events, effect record,
latency, token-counter availability and package-file hashes. Its SHA-256 is
`ea4b07d3ff82c08f976a5decc5c1a1edbe44f408b3f8bdce8c6c7c2ce4301758`.

## Actual-model outcomes

The conversation ID is `d54510a3-1148-444a-b8c9-75c0f4387ff2`. All three runs
completed, and all three requested outcomes were achieved. Latencies below are
persisted run end minus start; they are individual observations, not benchmarks.
Input and output token counts are **unavailable**: persisted FoundationModels
metadata contains asset IDs and system version without token counters.

| Turn and exact prompt | Run ID | Actual capability calls | Revision | Latency | Observed result |
|---|---|---|---|---|---|
| Fresh: `List the layers and report their names without changing the map.` | `e42f85e7-27b7-4780-9861-6bf6a68ea934` | 3: `capability.registry.list`, `capability.registry.describe`, `layer.tree.list` | 16 → 16 | 11.041599 s | All six names reported correctly; map unchanged. |
| Continued: `Rename Alps QA06 to Native10 Relief.` | `8e8919e8-0919-4231-8a83-f93507794b5b` | 2: `layer.tree.list`, `layer.name.set` | 16 → 17 | 8.276387 s | Requested stable layer ID renamed once; visible sidebar and response agree. |
| Continued: `List the layers again to verify the renamed layer. Do not change the map.` | `47b8cf6d-260e-4805-996d-f3b4ef402226` | 1: `layer.tree.list` | 17 → 17 | 10.021563 s | All six names reported, including `Native10 Relief`; no further mutation. |

The names were `ne_110m_rivers_lake_centerlines`, `Alps QA06` (subsequently
`Native10 Relief`), `Contours QA06`, `Classes QA06`, `Contours QA09` and
`Classes QA09`. The document ID is `9152e991-a051-463e-a1c1-53010b13b8d3`;
the renamed layer ID is `011f3da5-5a99-443a-874c-88314c18a607`.
Tool-result linkage events without a capability ID are excluded from these actual
capability-call counts. The rename has one prepared/committed operation key:
`op:8e8919e8-0919-4231-8a83-f93507794b5b:2`.

## Native reproduction and document behavior

Use an owned disposable copy with these initial six layers at revision 16. The
executed copy was `/private/tmp/carto-m31-native10/Native10.bcarto`; its source was
`/tmp/m31-qa/Output Terrain Native06.bcarto`. Computer use began after the Mac had
been idle for several minutes, with no competing model run, build or test.

1. Open the isolated app and owned `Native10.bcarto` package. Show Chat with the
   toolbar Chat button; confirm interactive-preview scope and Apple's on-device
   model. Start a fresh conversation.
2. Click the Chat prompt field, enter the first exact prompt above, click Send,
   and wait for Completed. Check the actual six-name answer and revision 16.
3. In the same conversation, submit the second prompt. Wait for Completed and
   check that the sidebar shows `Native10 Relief` at revision 17.
4. Submit the third prompt in that conversation. Wait for Completed and compare
   its actual current layer list and answer to the sidebar. Revision stays 17.
5. Clear any Chat draft. Click the map canvas to make it first responder, then
   press Command-Z. The sidebar restores `Alps QA06` at revision 18. Press
   Command-Shift-Z; `Native10 Relief` returns at revision 19.
6. Press Command-S, then Command-W. Press Command-O, select the same owned
   `Native10.bcarto` package and click Open. Show Chat again. Verify the name and
   revision 19, Ready status, and all three restored answers without sending a
   new prompt.

An earlier Edit → Undo with Chat text still focused restored the last prompt draft;
it changed neither layer name nor document revision. The draft was cleared before
the canvas-focused document Undo above. That text action is retained as a focus
control, not counted as document Undo or an application failure.

After reopen, the store still contains exactly three runs and one unique effect.
Reopen reconciled the existing committed effect with an `inDocument` history event;
that reconciliation event is not another engine mutation. The unchanged revision
19, single operation key, restored history and run count establish **no observed
agent replay in this slice**.

## Preservation audit

A separate read-only audit of the original and saved `project.json` found exactly
two differences: `/revision` changed 16 → 19 and `/layers/1/name` changed
`Alps QA06` → `Native10 Relief`. All other parsed project properties, styles,
lineage and stable IDs match. The original package's five regular-file hashes
still match preparation evidence. Both managed terrain assets remain byte-identical.

Atomic export changed physical `data.duckdb` bytes while keeping its file size
18,100,224 bytes. **Logical database equivalence was not independently established**
in this slice. The project comparison and managed-asset equality do not imply that
stronger database claim. The structured evidence retains before/after hashes for
all five package files, including changed manifest and project files.

The consistent private SQLite backup is
`/private/tmp/carto-m31-native10/evidence/native10-after-reopen.sqlite`, SHA-256
`57f91a5a4bbb3625d7694ea7eb97c3e27133c97c97b9065ad9e0040cc7db15af`.
The documentation audit matched all archived run fields, event projections and call
counts to that backup. Each archived `transcript_sha256` hashes the parsed transcript
re-encoded with Python `json.dumps(sort_keys=True)` and its default spacing (UTF-8), rather than the SQLite column's
original UTF-8 serialization. The backup is retained privately, not committed.

## Artifact and model identity

The tested Debug app is a frozen copy from foundation train 10, ordered
#722 → #723 → #729 → #724 → #725, on base
`b8010812e2c3680884c518378902b9b0b9d91082`:

| Identity | Value |
|---|---|
| Tested merge | `449d007b3dbf1393e4c06c35a6f116f4f1cefab7` |
| Tested tree | `ae95df762d0c31f7246ce084c0c82fdc9c311edc` |
| App source tree | `9fde003ffe621f05dee67371c13654bab930a095` |
| Engine source tree | `d3b9c5ed7fe4a305bc41e281716c5095ec1376ee` |
| App build | `0.3.0 (3)` |
| Executable SHA-256 before ad-hoc signing | `6d4cdb24d63720f489f17416019d44682f38e4b8354e3973cadcd0f4226e199a` |
| Executable SHA-256 after ad-hoc signing | `9df5c244bb42ee98fc0c903e6747a53e7ae41f01e6c2d3445e4f21406b042e61` |
| Matching frozen CLI SHA-256 | `04f89e5c14ec8ded7c0042379f888ec0f8c93dbf79eff23317616b10fb72bd06` |
| Full CI log SHA-256 | `7ad43bb8cfba45f0a04392a2e1d273d1521577d4147893e4119e6d23aac95343` |

The full CI receipt is `/tmp/m31-full-train10-20261015/receipt.json`. The isolated
app is `/private/tmp/carto-m31-native10/Better Cartography.app`. Its test-copy changes
are the `CartoAgentQARoot` metadata selecting private temporary Models/Conversations
and ad-hoc signing. The embedded build record's `prepared; app not launched` status
is the original **prelaunch preparation status**; the run and native-action records
above describe the subsequently executed cycle. The JSON is preserved unchanged.
The matching CLI was frozen from the immutable published cache after a later
focused build changed the live CI worktree artifact; it was not used to perform
these production Chat edits.

All runs use `apple.system.default`, runtime `FoundationModels`, transcript version
`1.1`, on `Version 27.0.1 (Build 26A434)`. Actual transcript metadata consistently
records these local Apple assets:

- `com.apple.fm.language.instruct_3b.fm_api_generic_3b?variant=generic_sparse_16.1.0.13.103120,0`
- `com.apple.fm.language.instruct_3b.tokenizer?variant=generic_sparse_16.0.0.13.204691,0`
- `com.apple.fm.language.instruct_3b.fm_api_generic.draft?variant=generic_sparse_16.0.81525.13.204770,0`

## Acceptance boundary and next target

This demonstrates the first bounded production-Chat → shared edit → native document
Undo/Redo → save/reopen integration chain for #691. No full issue acceptance or
milestone dependency is closed. It supplies a concrete native path to expand as
operation-family prerequisites pass.

The result is **3/3 prompts in one conversation**, not repeated success qualification,
three independently qualified corpus runs, or a single-prompt compound workflow.
It does not transfer to the separate #682 headless Qwen attempt, where the ordinary
list task remained 0/1. No compound style request, Stop/cancellation, unrestricted
full capability scope, fresh-conversation rename repetition or actual 16-GB run was
performed here. Exact production input/output token use remains unmeasured. Verified
engine reads and correct visible answers here do not complete #666/#730's broader
scoring and model-delivery contracts. Retaining the copied package UUID also does
not qualify #537's Finder-copy identity requirement.

The known #495/M6 terrain refusal remained visible: “unresolved terrain projection
boundary exceeds 1/1024 output-pixel area.” This existing limitation is retained,
not newly attributed to the rename or declared resolved.

Next bounded functional target: improve #682's ordinary local-model read and
continued edit success with measured production budgets, then extend this native
chain to compound stroke/width/opacity edits and preservation of unrelated manual
properties as the controlled-entry-point prerequisites pass. Full #50 coverage,
≥100 frozen tasks, three actual runs each ≥95%, critical-integrity suites and the
unmet actual 16-GB qualification remain required.

## Design-baseline integration — 2026-10-15

The clean published evidence checkpoint
`90c542cb2ff6d15c9fd181f51db2c46f7bb43bf8` is preserved by
`codex/691-before-design-integration-90c542cb`; this branch was rebased without
conflicts onto `53e036144a91db120dba10add3801f994f047d5e`. Its `app/`, `engine/`
and `evals/` trees are identical before and after the rebase; the structured
native evidence is unchanged. The [consolidated baseline v0.2](../design/baseline.md),
DB-05/DB-07/DB-12, and registry-pinned
[shell v0.1](https://github.com/johnymontana/better-cartography/blob/22210969de10183873343c42f7314fa442f64aed/docs/design/reviews/699-shell-review.md),
SH-03/SH-04/SH-06, preserve document-owned Chat, factual completion, editor Undo
and restoration without replay. The pinned
[collaboration v0.1](https://github.com/johnymontana/better-cartography/blob/776db5a9103bcd3ba92658ca899d9c6c1b81c788/docs/design/reviews/700-collaboration-review.md),
COLLAB-001/002/006/007, applies to precise edits, immutable document ownership,
history restoration and text/document focus. The native sequence above supplies
bounded evidence for those behaviors on its named build, including the separate
Chat-text and canvas-document Undo observations. It does not qualify proposals,
same-UUID replacement, Stop, native accessibility or shell layout.

Train10's native 3/3 result and full CI remain historical evidence on base
b8010812 and its exact frozen app/engine artifacts. Neither is a fresh run of the
rebased branch or a current-main merge gate. No runtime or native action was
performed during this source-only reconciliation. Follow the concrete native
steps above on the next named production build, then expand only as the current
operation-family prerequisites pass. The
[native readiness review](../design/reviews/698-native-readiness.md) keeps #726/#727
as separate shell tasks and #507/#508 as their existing keyboard/proposal owners;
this integration adds none of their interactions or later capabilities. No
contract conflict was found within this evidence-only slice. Current-main full
CI and remaining native/model/integrity qualification are pending. The one-time
design-PR exception does not apply to implementation, and all #50 qualification
gates remain unchanged.

## Native Qwen read, Stop and restoration — cycle12

Root subsequently exercised production native Chat on the separate #682 candidate
`4452c52937f867cd02df78d627c45b5765391216`, app tree
`b452667e3eca6a6ca783656713d4cb9d140fae64`, engine tree
`ba371742a111d6a960d63f7573578165de8cf62d`. This is evidence for that candidate,
not a runtime test of this documentation branch. The
[bounded metadata archive](691-native12-cycle01-summary.json) projects the private
source receipt whose SHA-256 is
`001e317291d3cd7d7ac493335004821210b22f42120fd0e1ec167128fa5c777f`;
raw prompts/events, SQLite, binaries and model weights remain private.

Two ordinary layer-list tasks completed with the actual current read and both
correct names: **2/2**, at 17.0012s and 15.3883s. Both used fresh conversations;
the second followed the separate Stop scenario. Each has two manifest capability
calls (schema description and `layer.tree.list`) and one substantive successful
read at revision 38. Qwen3-4B-Instruct-2507-4bit was pinned to
`50d427756c6b1b2fe0c0a10f67fbda1fc8e82c1b`, runtime mlx-swift-lm 3.32.3,
through native Chat's enforced `interactivePreview` scope. Exact model-template
input counts were respectively 2754/2902/3058/3345 and
2754/2901/3056/3342, within the production 4096 context and 512 output reserve/cap.
Actual output tokens were not retained and remain unavailable. The first
completed read and answer survived Save → close → reopen with Ready status and
one existing run, without observed replay.

The separate actual native Stop button scenario passed **1/1**: a substantive
read remained recorded, the run became canceled, and no `agent.response` was
accepted. Its 10.4199s is total run duration, **not cancellation latency**;
physical cancellation latency was not established. A fresh read completed
afterward. Across these three runs revision stayed 38, full parsed project JSON
was unchanged and there were zero effects. These observations support the
already-cited SH-03/SH-06 and COLLAB-002/004/006 restoration and truthful Stop
requirements. They do not establish held-effect/job/persistence races, continued
conversation success, edits, full scope or subsecond Stop.

The actual machine was M3 Max, 64 GiB on macOS 27.0.1. Offline environment metadata
and local model paths were recorded; **native OS-level network confinement was
not established**. Current-main full CI, qualifying corpus/three >=95% runs,
actual 16 GB, critical integrity, cartographer/visual and VoiceOver gates remain
unmet or pending as separately recorded. This archival follow-up only read and
projected existing evidence and checked its diff; it performed no new model,
GUI, build or test execution and closes no acceptance dependency.
