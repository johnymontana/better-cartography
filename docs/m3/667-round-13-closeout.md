# Round13 close-out


The order **#661 → #663 → #665** passed local CI merge
`ec69020deed41e3a07f6ff41cebef5c2bc8ce232` against main
`76b42e9c76f06789adfd9ce86819e7767e6f9bfd`. Ordered GitHub merges produced clean
main `25c0d7e8a14665f10e7f7b4fd5aa21913c6d556a`; remote and local trees both equal
**`1cb28400e239df8e1bd68302a501cd4cc6945554`**, the exact tested tree.

| PR | Pinned tested head | GitHub merge |
|---|---|---|
| #661 | `3b6d7abdf7e185533e1c8ac60e6d3ae2369a02bd` | `fd1e9c426a62eff48e2687491e2603ca393f2f45` |
| #663 | `a80cb2e7c894e575c1aaa45d6a96f497d512a436` | `d669bc1b366103c51170a594bf3a5b0f63f9db2d` |
| #665 | `81a6df052bcee4e62d8c60c50d5d371cc22359dc` | `25c0d7e8a14665f10e7f7b4fd5aa21913c6d556a` |

All **1,756 engine tests**, **164 native +343 Agent tests** and 114 infrastructure
tests passed. Six retained engine skips and two ignored doctests are unchanged.
Strict format/Clippy, deployment, local-only, schema/manifest completeness,
required GPU paths, benchmark budgets, CLI renders and exports passed. Scene
A/B deltas **+0.3%, +0.0%, −0.5%, −0.6%** passed the +10% gate.

The initial train also passed, but main advanced through brand-only #658/#664
before merging. The merge guard refused before any M3 merge. Every step reran
against updated main; both logs/hashes and the ordered merge receipt are retained.
There was no failed-test retry in round 13. Intervening commits changed no runtime,
app identity or CI workflow. #660 round12 close-out, #659 terrain callback repair
and #662 timer-fixture repair are now merged and closed.

#659 reuses physically guarded cubic sampler storage across provider windows and
avoids idle canvas receipt callbacks. An independent analytical-plane regression
uses eight host callbacks for 1,024 samples; the old-source negative control uses
1,031 and fails that regression. Numeric loops/tap limits and terrain quality
remain unchanged. #662 extends only the test observation deadline beyond the
existing production five-second fallback and actor/GCD delivery; production
policy/timing is unchanged.

Actual computer use ran the source-qualified frozen Debug app at
`7aa1aba12a67d6aa75f69ed73d9c11c03105323a`, tree
`f751d5f356d40ce38b5fc8a661518e9016d7cfc8` on the actual 64 GiB M3 Max.
**Better Cartography / `com.bettercartography.app` are preserved.** The exact 30 m
Tetons relief reached visible Final; first observation was 132.076 s after opening,
an upper bound, with exact completion time unmeasured. Pan, Zoom to Fit and window
resize retained prior compatible relief while updating. Undo cleared the owned
fixture's edited state; closing it reduced its process to idle. Restored user
documents remained untouched. The refusal-profile vector check showed an
explicit banner; Retry preserved the same-budget refusal. The same vector package
rendered without a banner in a separate recovered-profile process.

This resolves #659's functional native failure. It does **not** qualify formal
p95/latency, actual model/terrain coexistence, an actual Agent Stop, or in-process
capacity recovery. The sampled screenshot displayed Final while accessibility
text still said Rendering; both observations remain in the receipt without an
inferred cause. #639/#325 and #629/#326 remain open for production runner/control
integration and remaining actual model/native gates. #44/#579/#329/#45/#331/#506
implementation continues. #666 adds actual verified-tool-result assertions before
read-only query corpus qualification; unchanged initial fixture state is not
proof of a performed inspection.

#42 is currently closed on GitHub; that store delivery does not satisfy #509/#511
model qualification. Owner constraints/context/terrain scheduling/selective revert
and download/Tetons approvals persist. **Actual 16 GB qualification remains UNMET**,
with no waiver or extrapolation. #510 integrity, #511 real corpus runs, #46/#47
human checks and #50 owner acceptance remain open.

Structured evidence: [`m3/667-round-13-receipts.json`](m3/667-round-13-receipts.json),
[`m3/659-native-observations.json`](m3/659-native-observations.json),
[`m3/659-native-capacity-recovery.md`](m3/659-native-capacity-recovery.md),
and [`m3/662-admission-test-deadline.md`](m3/662-admission-test-deadline.md).
