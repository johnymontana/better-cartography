# #682 allowed-mode MLX greedy candidate

**Retired after cycle 22.** The actual Qwen rename again failed after its layer
read on malformed tool syntax, with no effects. A fresh/continued read pair and
the separate continued Stop probe passed, as did the Stop prerequisite listing;
those read successes already worked under provider defaults. No new user task
was demonstrated. Restore provider-default sampling and retain only bounded
requested-mode audit metadata. The candidate's source and all attempts remain
in history; this text does not rescore earlier failures.

This candidate changes one requested generation option for acquired MLX providers:
`samplingMode: .greedy`. Apple System providers retain their default sampling.
Tool mode remains the SDK's normal allowed mode, numeric temperature remains
unspecified, and the production context/output budgets remain 4096/512. No SDK,
schema, parser, authorization or completion contract changes.

The pinned SDK at `3b339ad6e3b3f44c8121ecff5131c7fd55e075e6` maps greedy sampling
to its existing argmax sampler. The previous nil MLX option uses the SDK default
temperature 0.6. These are source facts, not measurements of model behavior.
The actual-executor audit now records the bounded requested `sampling_mode`,
separately from the unspecified numeric temperature. It does not claim a measured
backend temperature or deterministic GPU execution.

The purpose was to measure whether the existing sampler improves the malformed
mutation-tool syntax observed in ordinary rename requests. Quality benefit is
unproven at this source checkpoint. Every actual attempt, including failures,
must be recorded separately from scripted option-forwarding tests. Repeat the
ordinary fresh/continued read pair and a separate Stop probe to detect regressions.
Keep provider identities and previous source checkpoints separate.

This has no interaction redesign. Design baseline v0.2, shell SH-03/SH-06
(`22210969`) and collaboration COLLAB-002/COLLAB-004/COLLAB-006 (`776db5a9`)
continue to require document binding, retained history, truthful progress and
explicit Stop. Native checks must use the resulting actual app: list, continue,
rename, inspect the actual engine result and final layer name, then verify Stop
and save/close/reopen. A successful mutation must additionally pass Undo/Redo.
The known #540 restored terminal-history gap remains a deviation. This candidate
does not activate native full scope or qualify those checks, full CI, the full
three-run corpus or actual 16 GB hardware.
