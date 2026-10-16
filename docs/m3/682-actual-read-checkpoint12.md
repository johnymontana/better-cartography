# #682 checkpoint12: fresh reads pass; continuation and rename fail

At production source115bc8c5 and test-only follow-up4452c529, actual installed-Qwen
fresh headless reads pass **3/3**. The third is the first turn of the continuation
case. Its second turn fails **0/1 continued reads**; direct rename fails **0/1**.
Earlier checkpoint09–11 failures remain **0/3**, unrescored. Bounded triage,
actual responses/results, source/model/OS identity, receipts and private artifact
hashes/paths are in [the JSON archive](682-actual-read-checkpoint12.json).
Full SDK prefixes, transcripts, stdout and SQLite remain in the unchanged private
artifacts; they are not duplicated in this archive.

Fresh runs397d2561-42d2-4af6-8053-f9810059e08b,
21a463e6-0931-41eb-85b4-a2f8bfd38bdd and
f3bf66bb-6ba3-4b0b-a458-554a32a3114a read actual layers, returned both names and
completed at revision38 without effects. The first two maximum actual inputs
were3489/3477 tokens under the unchanged4096 context/512 response reserve and cap.

Continued run e4703a34-75cb-4cb0-ad13-c056f21af5b8 answered from history twice
without any new tool call. Its current window contained layer_blend_list and
view_extent_get, with inspect available to reach layer_tree_list. Actual input
3325/3449 fit; this was not an overflow. The existing guard truthfully refused
completion without a substantive read for this request. Map revision38 remained.

Rename run8d1ae1ae-716d-4772-98db-2800764c374d made two redundant same-phase
controls, schema inspection and the actual layer read. The next request needed
3593 input tokens against3584 allowed, so admission refused before any edit or
plan. Final revision38 and state were unchanged; this is not a successful rename.

Focused setup attempt01 failed before tests (exit74). Attempt02 executed113 tests
in15 suites, with one obsolete expectation for a third recovery request after an
already valid terminal answer. The test-only follow-up removes that unreachable
finish and asserts the actual two requests, completed state and nil completion.
The affected six-test suite and fresh runner build then pass at4452c529. No full
113-test pass is claimed for that head. All failed receipts/log hashes remain.

The next source-only candidate clarifies current-request versus historical facts,
shortens the no-op phase response and records bounded scalar terminal SDK metrics.
It adds no routing, schema, workflow, permission or budget change. Older output
token usage is unavailable; new metadata cannot retroactively supply it. Actual
processor/request counting, repeated continuation/edit tasks, compound goals,
full CI/native full scope and16GiB qualification remain required.
