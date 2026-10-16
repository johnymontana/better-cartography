# #682 cycle 21: repeated current-read continuations succeed

The [bounded archive](682-actual-checkpoint21.json) pins actual source
`e2600d801edae0c131c8400ee682b6fd0a1b1fc9`, app tree
`08a872c81d00f307df6bfd0c6b4f1f2966217aa5`, the unchanged paired engine,
executable/model identities and every attempted turn. Production context/output
limits remain 4096/512; ordinary prompts, model pins and baseline are unchanged.
Generation retains normal provider defaults: no greedy sampling, SDK patch,
parser repair or new plan protocol was activated.

Three independent Qwen fresh-listing/current-listing pairs pass **3/3**, with
**6/6 requested turns** successful. Each turn performs its own actual
`layer.tree.list`, then reports both Tetons Lakes and Waterways. A separate
Apple System pair passes **1/1**, or **2/2 turns**; it has not been repeated.

| Actual process case | Fresh listing | Current-listing continuation | Result |
|---|---|---|---|
| Qwen pair 1 | 6.407 s | 5.564 s | 2/2 turns |
| Qwen pair 2 | 6.384 s | 5.565 s | 2/2 turns |
| Qwen pair 3 | 6.359 s | 5.550 s | 2/2 turns |
| Apple System pair | 6.242 s | 5.837 s | 2/2 turns; one pair only |

This corrects the observed same-document, current-revision layer-read
continuation failure in these controlled cases. Unlike cycles 19–20, the actual
continued request now offers `layer_tree_list`, and actual engine receipts prove
the requested new read occurred. The five continued-request live-prefix artifacts
(four complete pairs and the separate Stop case) were independently reassembled
and their chunk counts, byte sizes, hashes and tool names checked. The archive
publishes only the bounded tool-name/scalar projections, not full prefixes,
history or arbitrary model-delivery claims.

An additional fresh Qwen listing, prerequisite to the separate Stop probe,
passes **1/1** in 6.368 seconds. It is an independently attempted ordinary turn
and is counted once. The following continuation is intentionally cancelled
and is excluded from ordinary completion counts.

**Rename still fails 0/1.** Qwen performs an actual layer read, then emits
malformed tool syntax; no rename occurs. Its actual inputs 2491/2775 fit and
the run lasts 8.027 seconds. Across this cycle, Qwen therefore records **7/8
ordinary requested turns**, including the Stop prerequisite; System records
**2/2** separately. This is a small listing regression result, not general
agent reliability or a corpus pass rate. Compound styling, preservation of
unrelated manual properties during edits, and the existing explicit-style
routing gap remain unqualified.

The continued Stop probe passes **1/1** after the successful first listing.
The second run's persisted fitting actual request has a complete, hash-verified
window containing `layer_tree_list`. Explicit Stop to observed `done` is
**0.203933 seconds**; Stop to observed child exit is **0.227558 seconds**. The
matching second run and terminal summary are cancelled, no effects or
in-flight/unknown outcomes remain, stdout reaches EOF, and the child exits zero
without forced cleanup. The coarse v1 `done.outcome=refused` is not ordinary
task success. This tests Stop after request-admission observation, not precise
GPU-token-loop, prefill, fast-forward or held-native-work entry; it does not
qualify native Chat Stop.

All **six full parsed saved project JSON** files directly equal the frozen
baseline. They retain revision 38, no effect-ledger entries and project SHA-256
`e58dab52d8d7d5e043996f9054a68285b81b0f5d95c0c697757a2d70ce76b96a`.
These comparisons cover three Qwen pairs, the System pair, the Stop process
and failed rename. They are stronger than extracted-layer comparisons but are
not all-package byte or filesystem comparisons. Same-PID network-denial evidence
remains qualified for each headless runner; trusted headless full scope does
not activate unrestricted native scope.

Every actual input count fits the unchanged 3584-token input allowance. The
largest Qwen read input is 3040, leaving 544 tokens; the largest System read
input is 2668, leaving 916. The archive records per-request headroom and all
per-handle SDK metrics. Successful Qwen handles report terminal SDK output of
17 tokens each; System reports 25 and 23. These reports cover terminal SDK
results, not all internal requests or run totals. Failed rename and cancelled
handle usage remain unavailable `null`, never zero.

The first focused attempt remains **failed**: 66 tests in 8 suites, 1 issue,
81.855 seconds of test execution (114.701 seconds for the enclosing command),
at source `607787aa747d95931c88d24592b782ed045a3936`. The explicit-style fixture
incorrectly assumed fresh routing selected `style_simple_get`; existing fresh
routing selects `layer_style_set`. The correction compares the actual fresh
and continued windows and explicitly retains that existing gap, without claiming
a successful style read. Production Agent sources, app sources and engine trees
are identical between that attempt and the corrected source.

The corrected focused run passes **17 tests in 2 suites** in 30.932 seconds
(41.786 seconds enclosing command), then builds the fresh runner in 6.643 seconds.
The other seven suite passes remain historical evidence from the first attempt;
they are not rescored or claimed rerun at the corrected commit. Neither focused
attempt is current-main full CI or actual-model qualification.

Qwen cycles 12–21 now record fresh reads **13/15**, all follow-ups **4/12**, rename
**0/11**, and follow-ups after a successful initial read **3/10**. This cycle adds
four successful fresh reads, including the separate Stop prerequisite, and three
fully completed continuations. The intentionally stopped continuation is excluded.
Earlier cycles 09–11 fresh failures remain **0/3**, unrescored; the debugger-assisted
rename failure and System results remain separate.

The observed layer-read eligibility blocker is resolved for this bounded headless
scenario; no milestone acceptance gate is retired. Native verification is pending
at this headless checkpoint. Next, check the repeated-read behavior in the frozen
Native 21 app. Afterwards, an allowed-mode greedy sampling experiment for mutation
syntax may be measured separately; it is audited but unactivated here. Normal
review/current-main full CI, native integration, at least 100 tasks with three
actual runs at least 95% each, and actual 16 GB qualification remain required.
