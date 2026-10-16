# #682 native12 bounded read/Stop/reopen evidence

Root exercised the frozen4452c529 native app with the actual installed local Qwen
pin and MLX runtime3.32.3 on the recorded64GiB Mac. **Read tasks pass2/2**; a
separate **Stop scenario passes1/1**. Stop is not a third read-task success.
[Bounded metadata](682-native12-metadata.json) retains source/app/engine/executable
hashes, model, OS, actual call IDs/counts, reported input counts and private backup
hashes. Original evidence SHA256 is
`001e317291d3cd7d7ac493335004821210b22f42120fd0e1ec167128fa5c777f`.
No SQLite, full prompt/transcript, binaries or weights are committed here.

Read5de1e890 completed with both actual names at unchanged revision38 in17.0012
persisted seconds. Cmd-S, Cmd-W, Cmd-O and opening Chat restored the answer/read
receipts in Ready state without a new run. In a fresh Chat,54ac2dbd was stopped
using the actual button after an actual read; it cancelled at10.4199 seconds from
run start, retaining schema/read receipts and no agent.response. Another fresh
Chat read d6f232ea completed with both names in15.3883 seconds. Full project JSON
equals baseline and no effects were recorded. The owned app process was absent
after quit and frozen app files were unchanged.

The CUA Stop click/AX roundtrip2.4254 seconds is not precise physical cancellation
latency. This does not qualify a held-effect race or independent jobs. Native OS
network confinement was not established: the frozen offline bundle metadata and
local-only inference path are the evidence. Scope remained interactivePreview;
this is not full native capability or16GiB qualification, nor proof for the next
source-only instruction/metrics candidate.

Concrete repeat steps: open the owned baseline, select the recorded installed
Qwen profile, request current layer names and compare actual read receipts; save,
close and reopen, then verify history/Ready without replay. In New Chat, repeat
the read and press Stop after its actual read; inspect cancelled state and retained
facts. In another New Chat, repeat the read and compare full project JSON/Undo
state to baseline. Do not infer rollback or permission from generated text.

These checks follow SH-03/SH-06 in699-shell-review.md at22210969 and
COLLAB-002/004/006 in700-collaboration-review.md at776db5a9, with exact pinned
references and narrower scope in [the design integration note](682-read-answer-simplification.md#design-baseline-and-integration).
Accepted prototype direction remains separate from native implementation evidence.
