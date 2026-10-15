# #682 checkpoint11: answer arrived, completion failed

The actual Qwen ordinary read failed0/1, making checkpoints09–11 **0/3 tasks
achieved**. It is not retrospectively rescored as a pass. At source
`a0eac6e60dc84c8e21069baf1a92b2a0f7e43381`, focused checks passed99 tests in14
suites including pinned offline processor parity. The first focused attempt failed
two fixture expectations because same-UUID package reopen intentionally advances
revision. Both receipts and diagnostic/log hashes are retained in
[the JSON archive](682-actual-read-checkpoint11.json). No failed run is erased.

Actual run `97b701da-f22e-40c3-ae48-d22eac018ce3` took13.53959 persisted seconds
and16.33183 process seconds. This is functional diagnostic evidence on the recorded
64GiB Mac, not quiet timing or16GiB qualification. The source, runner/native hashes,
pinned model `50d427756c6b1b2fe0c0a10f67fbda1fc8e82c1b`, options, full transcript,
actual tool results, network-denial proof and exact request prefixes are retained.
The runner SHA256 is
`f6a18f403cc4752fb56f8e2b7d10e6399e7536f2c57a15996166b4cbed188117`.

The model made a same-phase no-op, inspected `layer_tree_list`, and called the
actual read successfully. It then returned this real terminal SDK response text:

```json
{"summary": "The layers and their names are:\n- Tetons Lakes\n- Waterways", "outcome": "done"}
```

That text is persisted as `agent.response`; no actual finish call occurred. Its
JSON-looking fields are model-authored text, not a control invocation or engine
proof. Actual input counts were2907,3062,3215,3499. Requiring a completion recovery
proposed4080 input tokens against3584 allowed under unchanged4096/512 limits,
and admission refused it. Final revision38 and actual map state were unchanged;
there were no effects or unknown/in-flight work. Output token usage is unavailable.

The next source-only correction permits an actual successful terminal typed
response after a current substantive read to end an observation without finish.
It retains current epoch/revision/binding, zero effective effect attempts,
pending/failure/Stop and final recheck guards. Plain answers do not synthesize
completion, witnesses or goalEvidence. New source tests are uncompiled/unexecuted;
actual-model quality, full CI/native acceptance and16GiB qualification remain open.
