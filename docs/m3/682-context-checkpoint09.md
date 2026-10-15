# #682 checkpoint09: actual ordinary read failed; source correction pending

The one actual installed-Qwen ordinary task **failed (0/1)**. The request was
“List the layers and report their names without changing the map.” It inspected
the `layer_tree_list` capability schema, then failed without an actual layer
read, admitted goal plan, answer or effect. Final project revision38 and all
layer/style/opacity state were unchanged. No retry, rename or compound trial
followed. The exact owned transcript, actual calls, accounting reports,
identities, confinement and failure limits are retained in
[682-schema-checkpoint09.json](682-schema-checkpoint09.json). Raw SQLite stays
local; the failed preflight setup attempt is retained separately in that report.

The actual run was `daf2b6da-f942-4762-8a80-e5bbb044c7f8` on4ae095a1/app9cf5b5c3/
engineba371742 using runnerc65a15b4, built from the identical9ede57a9 app/engine
subtrees. Installed text was the catalog-pinned Qwen3-4B-Instruct-2507-4bit at
50d427756c6b1b2fe0c0a10f67fbda1fc8e82c1b. A same-PID denied-socket probe followed
by actual runner exec verified OS network denial. Default context4096,
response reserve/cap512 and host domain window2 stayed unchanged. The stored run
lasted9.208 seconds; driver wall time was10.179 seconds. These are diagnostic
observations on64GiB with the native app open, not quiet performance or16GiB
qualification. Separate root System/native evidence is not evidence for this
Qwen run or source candidate.

Source inspection found a concrete accounting bug: the complete-input guard
compared the selected pinned reference with revision-nil `TestSubjects.text`.
Both actual SDK requests consequently used `tokenizerEstimate` (2205/2331),
not `modelTemplate`. Their reported fit was explicitly estimated. The prior26
processor matches remain valid for their recorded requests/token IDs, but used
unpinned fixture identities and did **not** test the pinned production guard.
Those earlier artifacts and the original failed actual-Qwen cases are preserved.

The actual generation failure reason cannot be recovered from this build's
artifacts. Stderr is empty, the stored transcript ends with an empty response,
and `run.ended` records terminal state/transcript flags, not the actual runner
message. No parsing, budget or model-quality cause is inferred from that absence.

## Approved source-only correction

Exact input counting now requires the actual selected catalog entry, its exact
pinned reference, and the snapshot metadata captured by the loader that produced
the tokenizer. The three existing headless/native model construction sites pass
their catalog entry. Unknown, unpinned, mismatched, vision, media, separate-output-
schema and reasoning-option inputs remain unqualified for complete template
counting. Installed default-counter and processor fixtures now use the real
catalog pin; no production budget, tool, prompt or routing change is included.

Headless finalization also writes `terminal-summary.json`, a private0600 sidecar
from the last actual `AgentRunSummary` and run ID. It retains terminal stage,
disposition, revision and tool count plus a credential-redacted message limited
to4KiB, with its complete redacted-byte count/hash and truncation flag. It is
explicitly a runner diagnostic, not generated answer or engine success evidence.
No raw error text enters public IPC. An absent actual summary is reported absent.
Existing verified engine results and successful finish-summary storage stay
separate. Focused source tests cover pin mismatches, real pinned SDK/tokenizer
counting, unsupported shapes, bounded Unicode/redaction, missing summaries and
an actual scripted SDK failure through the production headless runtime.

These corrections and new tests are **uncompiled and unexecuted** pending an
independent source review and a separately allocated focused build window.
#682 and full-agent acceptance remain open. No instructions were simplified in
response to an unknown terminal reason, and no new orchestration was introduced.
