# #691 native21: fresh and continued reads succeed; early Stop history remains incomplete

Actual production Chat on #682 source
`e2600d801edae0c131c8400ee682b6fd0a1b1fc9` completed both ordinary requests:
a fresh listing and a same-conversation current-map follow-up. Each performed its
own `layer.tree.list` and reported both correct names. This is **2/2 ordinary
requests**, comprising fresh read 1/1 and continued read 1/1. It improves the
continued-read result from [native15](691-native15-cycle01.md), which was 0/1;
the earlier failure remains unchanged evidence for its older build.

A separate third request was intentionally stopped during preparation. Its visible
Stopped outcome and persisted cancelled run are cancellation evidence, not ordinary
task success. Reopen omitted that stopped prompt and status from visible history;
#540's durable-history gap remains open.

The [bounded summary](691-native21-cycle01-summary.json), SHA-256
`7fb86b135e9757e4413a1cf5a8e2a64e03ff3d26730f76c92a716ec713b26f7f`, pins
requests, actual engine results, model-delivery checks, input audits, SDK generation
metrics, live-prefix scalar projections and frozen artifact identities. No raw
prefix, schema, instruction body or full SDK transcript is published.

## Actual requests and results

All three runs belong to conversation `6d163e2c-5dfb-4c74-aa0b-8b46dc2a5cda`.
The ordinary requests used pinned local
`mlx-community/Qwen3-4B-Instruct-2507-4bit` at
`50d427756c6b1b2fe0c0a10f67fbda1fc8e82c1b`, mlx-swift-lm 3.32.3,
4-bit/group-64, 2,277,298,813 weight bytes, on Apple M3 Max / 64 GiB.
Production scope remains `interactivePreview` with context 4096 and response
reserve/maximum 512.

| Exact prompt and run | Actual result | Persisted run duration |
| --- | --- | --- |
| Fresh: `List the layers and report their names without changing the map.` — `a1261a3f-3b9d-4ee9-bb73-ddfa7671b79f` | One actual `layer.tree.list`; `Tetons Lakes` and `Waterways`; Completed | 6.486072 s |
| Continued: `List their names again using the current map.` — `50518acf-3d94-439f-a8df-2982c0adfa7f` | Its own current `layer.tree.list`; both names; Completed | 5.832375 s |
| Same follow-up, then immediate explicit Stop — `b9dc5b05-fe0c-4870-bbe7-41af116fb823` | Cancelled during preparation; no provider acquisition, persisted `user.prompt`, executor request or tool call | 0.030446 s run record; **not measured Stop wall latency** |

Actual engine calls are counted from current-run capability-bearing events. The
continued SDK transcript also retains the earlier read; those retained call names
are not two current-run calls. Each small current result was independently matched
by operation key to valid, complete model-facing fenced JSON containing both rows.
This separates actual engine evidence from the result delivered to the model,
without claiming the broader #666 scoring or oversized #730 delivery gates passed.

| Request | Actual executor input counts | Terminal SDK generation usage |
| --- | --- | --- |
| Fresh listing | 2431 → 2715; exact `modelTemplate`; both fit with 512 reserved | Input 2715, output 17; SDK total 5188.501 ms |
| Continued listing | 2748 → 3032; exact `modelTemplate`; both fit with 512 reserved | Input 3032, output 17; SDK total 5657.558 ms |
| Intentional preparation Stop | None | No generation metrics or stored transcript |

SDK token usage is scoped to the terminal generation result, not summed run usage.
Reasoning-token and cancellation-latency fields remain null. Run elapsed values are
individual persisted start/end differences, not warm p95 or precise cancellation
latency. The early Stop model identity remains `awaiting local provider`.

Six private live-prefix captures (two proposed, four actual-request) were independently
reassembled from 36 chunks. Order, count, byte length, whole-capture SHA-256 and
bounded instruction/prompt text hashes matched. All captures report complete,
unsupported-shape false and history-payload-retained false. Each exposes seven
live tool names: `discover_capabilities`, `inspect`, `switch_phase`, `ask_user`,
`finish`, `layer_tree_list`, `layer_blend_list`. No live schema or description was
truncated. Published projections contain only scalar measurements and tool names;
private prefix content stays in the original local backup.

## Native steps, draft preservation and reopen

These are the executed computer-use steps and observations, not another app run
performed while preparing this documentation:

1. Launch the frozen owned app and open
   `/private/tmp/carto-m31-native21/Native21.bcarto`. Show Chat, confirm preview
   scope and the pinned Qwen text profile, and start a fresh conversation.
2. Enter the exact fresh prompt above and click Send. Wait for Completed. Inspect
   the current engine receipt and both names in the generated answer.
3. In the same conversation enter the exact follow-up and click Send. Wait for
   Completed. Confirm a second actual current-map receipt and both names.
4. Enter that same follow-up a third time, click Send and immediately click the
   explicit Stop control. Observe Stopped. Do not count this as a completed read.
5. Enter an owned unsent QA draft. Hide Chat using its toolbar control, show Chat
   again and confirm the draft survived. Explicitly clear the draft before Save.
6. Cmd-S, Cmd-W, Cmd-O; select the same owned absolute package path and Open.
   Show Chat. Both successful answers and their two actual receipts are restored;
   Chat is Ready without new inference or replay. The stopped third prompt and
   terminal status are absent from the reloaded visible history.
7. Quit using Cmd-Q. Verify physical process absence before making the consistent
   SQLite backup and checking the saved project and frozen app files.

SQLite retains the early Stop run's `run.started`, `goal.set` and cancelled
`run.ended`, but **no `user.prompt` event**. The visible-history omission therefore
includes a new early-Stop missing-prompt case alongside the previously observed
terminal-status gap. #540 owns the gap; this evidence establishes neither its root
cause nor a fix. The two-session store contains exactly the original three runs,
revision 38 throughout and zero effects. No automatic resume or replay was observed.

The full parsed saved project equals the frozen baseline; both project files have
SHA-256 `e58dab52d8d7d5e043996f9054a68285b81b0f5d95c0c697757a2d70ce76b96a`.
This includes unrelated manual styles, layer IDs and opacity values. Logical
`data.duckdb` equivalence was not separately established.

## Frozen provenance and acceptance limits

This runtime used app tree `08a872c81d00f307df6bfd0c6b4f1f2966217aa5`, engine tree
`ba371742a111d6a960d63f7573578165de8cf62d`, build `0.3.0 (3)`. It was not built
from this documentation branch. The build receipt passed and its paired native
artifacts were unchanged; the summary preserves all hashes. All 31 frozen app files
still match preparation. The local test copy changes only Debug QA storage/offline
metadata and ad-hoc signing; model assets, permissions and preview scope are unchanged.
Model inventory hashes describe preparation; this archive did not rehash all model
files after the run.

Actual process provenance identifies PID 92140 at the owned app path. The quit
receipt records physical absence. Consistent backup:
`/private/tmp/carto-m31-native21/evidence/native21-after-quit.sqlite`, SHA-256
`f2613662426612aa040a5f22c6ffc4eaaf6e59b60cc3b8d6968c831c9e3c3740`.
Native OS network confinement was not established; offline metadata and the local-only
provider path are separate evidence.

Design baseline v0.2 applies with pinned
[shell revision `22210969de10183873343c42f7314fa442f64aed`](https://github.com/johnymontana/better-cartography/blob/22210969de10183873343c42f7314fa442f64aed/docs/design/reviews/699-shell-review.md)
**SH-03/SH-06**, and
[collaboration revision `776db5a9103bcd3ba92658ca899d9c6c1b81c788`](https://github.com/johnymontana/better-cartography/blob/776db5a9103bcd3ba92658ca899d9c6c1b81c788/docs/design/reviews/700-collaboration-review.md)
**COLLAB-002/COLLAB-004/COLLAB-006**. Draft retention, document binding and truthful
Stop are the relevant checks; missing stopped history remains a deviation under
#540. Accepted design direction is separate from native qualification, and this
cycle does not implement #726/#727 shell work or alter #507 Escape behavior.

No edit, document Undo/Redo, compound style task, manual-edit contention or unrestricted
full scope was verified on this build. No full CI, actual 16-GB qualification,
≥100-task/three-run/≥95%-each qualification, accessibility/visual/human acceptance or
full #691/#50 completion follows. This bounded cycle resolves the previously failing
continued-read scenario for one observed native attempt. Next target remains reliable
ordinary rename and inspect → edit → verify, followed by Undo/Redo and save/reopen
on the same identified candidate, while preserving the #540 history failure.
