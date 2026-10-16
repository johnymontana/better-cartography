# #682 checkpoint 15: plan-prerequisite text does not establish edit success

The candidate at `f2b427d80155c3b6d0848238fa14c494ba11f8b1` passes 56 focused
tests in six suites and builds a fresh runner. The actual fresh read passes 1/1;
the continued read fails 0/1, and rename fails 0/2. Across checkpoints 12–15 this
is **6/6 fresh reads, 0/4 continued reads and 0/5 renames**. The earlier
checkpoint 09–11 fresh failures remain **0/3**, unrescored. #682 remains open.

[The bounded JSON archive](682-actual-checkpoint15.json) allowlists triage,
identities, actual map/registry results, short answers, counts, terminal metrics,
focused receipts and private artifact hashes. It is below 64 KiB. Full prefixes,
SDK transcripts, stdout bodies, SQLite and executables remain private; no new
model turn, build or test ran while archiving this evidence.

| Task / run | Actual result | Persisted run | Actual executor input counts | Model tool attempts / manifest calls |
| --- | --- | --- | --- | --- |
| Fresh read 9eb85207 | Actual layer read; both correct names returned |10.1160s |2896,3021,3309 |2 /1 |
| Continued read 3b39f619 | Schema only; malformed_syntax after the next fitting request |8.6048s |3154,3168 |1 /1 |
| Rename01 0b96dad9 | malformed_syntax; zero tool calls and no edit |7.4178s |2816 |0 /0 |
| Rename02 8a769ee8 | Redundant question without actual layer read; no edit |10.7622s |2816,2960,3094 |3 /1 |

Every run retains revision 38, unchanged project JSON and zero effects. Schema
inspection is not the requested current map read. Neither refusing malformed
output nor preserving the map counts as completing the rename.

A separate post-run audit compares full parsed project JSON for all 11 process
cases across checkpoints 12–15 with the frozen baseline; every project is equal.
Its bounded receipt and hash
`88fb134e2a6220c1fed2ba0759c4d5ab8903009bef1408bad2ea6d808ab5f88c`
are archived. This is a post-hoc comparison, with no rerun or task rescore; all
original failures remain.

Rename02 asks, “What is the exact name of the layer currently labeled as
'Waterways' in the document?” after only inspecting the layer-list schema. The
harness then finalizes the pending clarification: the recorded `done` outcome is
`clarification`; the question is dismissed and the persisted run/terminal summary
are `cancelled` with “Stopped by the user.” These are retained facts of harness
cleanup, **not an explicit Stop test**, user-approved cancellation or successful
clarification/rename. The earlier native12 Stop scenario remains separate.

The fresh read's terminal SDK result reports 3309 input/17 output tokens, with
reasoning usage absent. Failed handles have unavailable usage. SDK result usage
is not a run or internal-request total; no count is inferred from the 512 response
cap. The archive distinguishes SDK executor requests, generation handles, model
tool attempts and actual engine manifest calls. Persisted run, host process,
observed handle and reported SDK durations are different measurements.

The focused Swift Testing summary is 56 tests/six suites passed in 71.143 s; the
surrounding `xcodebuild test` command takes 85.6103 s. The legacy zero-test XCTest
summary adds no passes. Runner build takes 5.8246 s. Receipt/log hashes and paired
artifact identities are retained; this is focused validation, not full CI.

The actual trials use the recorded Qwen pin and runner SHA256
`48c1c9a0c5e4a3b44108a2942e3a61a57815d229ba3c888b8b5831b671e8d8bc`,
unchanged 4096 context/512 response limits and two-domain window. Full-scope
headless diagnostics do not activate the native full-agent gate #691. The
same-PID network-denial probes are bounded offline evidence, not full privacy,
latency, actual 16 GiB or model-quality qualification.

Design baseline v0.2 and the pinned shell revision
`22210969de10183873343c42f7314fa442f64aed` (`SH-03`, `SH-06`) and collaboration
revision `776db5a9103bcd3ba92658ca899d9c6c1b81c788` (`COLLAB-002`, `COLLAB-004`,
`COLLAB-006`) retain their boundaries: preserve manual/document state and report
actual work, permission and Stop outcomes. This archive changes no interaction,
draft/Undo ownership or authority and establishes no new native, cartographer,
visual, VoiceOver, corpus or M3.1 acceptance.
