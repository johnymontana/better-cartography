# #682 allowed-mode comparison baseline

This source checkpoint retires automatic MLX `toolCallingMode.required` after
the guided candidate at `70fbb2b0e4e062ab0c948e5d31e03281fab71345`.
Checkpoint 18 retains the actual failed rename and fresh/continued observations.
Those results do not establish a grammar-reserve
root cause, and no earlier attempt is rescored here.

Both selected MLX and System leases now use the provider's default tool mode and
the same plain-text observation instructions. The pinned MLX SDK resolves its
nil mode to native allowed generation. The 4096 context, 512 output reserve,
actual-input admission, selected local model and immutable tool window are
unchanged. The generic plan example remains removed. No pre-plan callable-window
filter is included in this baseline; that is a separate proposed experiment.

`GuidedToolModeTests` now checks both provider identities through the production
runner and actual SDK requests with a scripted read and natural terminal answer:
nil tool mode, bounded output, unchanged internal tool definitions, actual
current read, no effects and retained response text. The standalone required-mode
capability-preflight regression remains intact. Neither fixture runs an actual
model or establishes answer quality, latency, cancellation latency or native
acceptance. No build or test was run while preparing this source checkpoint.

Authorization, revision/lock checks, cancellation, plan normalization, literal
effect reservations and factual completion guards are unchanged. In particular,
read-answer admission proves neither semantic answer correctness nor coverage of
requested edits. Actual task oracles must compare the complete request with the
achieved state, including any read-only completion of an edit request.

The next comparison must pin this exact source and run the unchanged direct
rename and fresh/continued read prompts before changing callable-window
eligibility. Record every attempt, actual calls, requested/achieved state, token
counts, elapsed time and physical settlement. A refusal or completed wrong answer
does not count as supported-task success.

The existing design requirements and concrete native steps remain those recorded
in [the guided candidate](682-guided-tool-candidate.md): baseline v0.2,
SH-03/SH-06 and COLLAB-002/004/006 at their linked revisions. This checkpoint
changes no shell interaction or native scope and claims no design, CI, 16 GB or
milestone acceptance.
