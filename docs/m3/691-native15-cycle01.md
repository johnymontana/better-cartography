# #691 native15: fresh read works; ordinary rename and continuation fail

This is actual computer-use evidence from production Chat in the frozen Debug app
built from #682 source `6b856761a5c7b9d473b090b6a6af9b6eb7906894`, app tree
`601737294dbca95299a27d17d6c3c266fc93cdc3`, engine tree
`ba371742a111d6a960d63f7573578165de8cf62d`. It is not a runtime build of this
documentation branch. The [bounded summary](691-native15-cycle01-summary.json)
pins the app, build, private SQLite backup, model, requests and results.

Production Chat remains `interactivePreview`. The pinned local Qwen3 4B text
model ran on an Apple M3 Max with 64 GiB, using the existing 4096 context and 512
response budget. Native OS-level network confinement was not established; offline
metadata and the local-only provider path are separate evidence.

| Ordinary scenario | Actual result | Persisted run duration |
| --- | --- | --- |
| Rename Waterways to Diagnostic Rivers | Failed with SDK malformed_syntax before any actual tool call; Waterways retained | 7.458 s |
| New Chat: list layers and names without changing map | Actual layer.tree.list, both names, Completed | 10.056 s |
| Same Chat: list their names again using current map | Schema inspection only, then SDK malformed_syntax; no new map read | 8.961 s |

That is fresh read **1/1**, continued read **0/1**, rename **0/1** in this native
cycle. A truthful failure is not task success. All three runs are physically
settled, revision 38, zero effects. After Save, the full parsed project JSON equals
the frozen baseline. Run duration is not quiet warm p95 or cancellation latency.
Earlier native12 read and Stop results remain evidence for their older build.
No mutation succeeded here, so this cycle adds no Undo/Redo or Stop qualification.

## Concrete native steps and observed history gap

1. Launch the frozen owned app and open the copied Native15 map. Select Waterways,
   show Chat, send the ordinary rename. Observe Failed and unchanged layer name.
2. New Chat; send the listing request. Check the actual engine receipt, both names
   and Completed. In the same conversation send the current-map follow-up.
   Observe schema metadata, compaction notice and truthful Failed.
3. Cmd-S, Cmd-W, Cmd-O. The Open panel retained an unresolvable file-reference AX
   URL after atomic save; Go To the exact owned absolute package path enabled Open.
   Reopen, show Chat, inspect restored actual receipts and generated answer.
4. Chat is Ready and does not restart inference. The prior failed continuation's
   terminal status text is absent from the reopened Chat, although the actual
   stored run remains failed. This confirms #540's existing historical-outcome
   presentation gap; no new root cause or fix is claimed.
5. Quit with Cmd-Q; verify process absence, unchanged frozen app hashes, consistent
   SQLite backup, three original runs, no effects and unchanged saved project.

Design baseline v0.2 and pinned shell `22210969` SH-03/SH-06 plus collaboration
`776db5a9` COLLAB-002/COLLAB-004/COLLAB-006 require document binding, factual
progress and retained history without replay. The history gap remains a deviation
owned by #540. These checks do not establish full capability activation,
accessibility/visual/human acceptance, the full corpus or actual16GB qualification.

Next bounded target is the compact #682 model-facing plan candidate. Repeat these
ordinary requests, then a successful inspect/edit/verify/Undo/Redo/save/reopen
chain once edits actually work; preserve the failures above without rescoring.
