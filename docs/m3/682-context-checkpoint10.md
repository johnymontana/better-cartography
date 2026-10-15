# #682 checkpoint10: failed compilation and source-only follow-up

Root's focused attempts at6c2844be and93c12074 both failed during test-source
compilation. No selected test or processor result passed from these attempts.
The exact receipts, command/source/artifact hashes and compiler diagnostics are
retained in [682-schema-checkpoint10.json](682-schema-checkpoint10.json); full
logs remain at `/private/tmp/m31-682-cycle10` and its `-attempt02` sibling. The
actual ordinary-Qwen failure in checkpoint09 is unchanged, with no retry.

The follow-up fixes the remaining Swift Testing key-path macro assertion using
an existing compiled closure pattern. A constructor audit includes native
`ModelTimingRunner`: Measure leaves its provider registered after unloading, and
Chat reuses an identical reference, so that provider must receive the already
selected catalog entry too. Both debug-only probes now pass their already
loaded, validated optional catalog entry; uncatalogued subjects still remain
estimated. Existing headless/model-management constructors retain their entry.
No second source of model pins or provider replacement policy was introduced.

Headless finalization snapshots the actual summary and its run ID together,
before physical-settlement awaits, preserving existing outcome/Stop timing.
Success and actual scripted SDK-failure tests compare the private sidecar's ID
with the exact public terminal event, without exposing private error text.

The retained-provider regression extends the existing **explicitly opt-in**
`CARTO_AGENT_PROCESSOR_PARITY=1` test. It loads local weights, releases/unloads,
ensures a duplicate same-reference provider, reacquires, and checks the leased
counter against actual processor-prepared token IDs. It performs no forward
pass, download or generated model response. This proves the coordinator reuse
contract only when executed; the native Measure → Chat wiring still needs its
later actual native check. No public testing API or scheduler seam was added.

This follow-up is source-only, uncompiled and unexecuted pending review and the
next exclusive root window. Prompts, schemas, model protocol, routing, authority,
4096/512 budgets and actual task-quality acceptance remain unchanged.
