> **October 16:** Beta 0.5 is a feedback milestone and no longer the active one. The script's
> default `milestone` is now `M3.1 - Full Agent`; pass the next milestone in the sequence
> (M3.1 → M4 → M5 → M3.5 → M5.5) when M3.1 closes. Process rules are in AGENTS.md.

> **October 15:** Beta 0.5 (`docs/beta-0.5.md`) is the active milestone. The script now takes
> `milestone` (default `Beta 0.5 - Controlled tester build`), `triage` (the triage issue number,
> default #731) and `reviewers: 'both'` to restore the second reviewer; by default it
> runs one correctness review, files no issues and writes no evidence documents.
>
> October 14 scope update: `m3-round.js` is the historical full-M3 loop helper.
> The owner now prioritizes M3 Interactive Agent Preview #670; unfinished full-agent
> issues and #50 are in M3.1 milestone14. Read `docs/m3/671-interactive-preview-scope.md`
> and the current issue milestones before selecting work or posting acceptance.
> Do not infer full-agent completion from the narrower preview queue.

# Roadmap loop scripts

`m3-round.js` is the Claude Code Workflow script that ran rounds 1–7 of the M3 Agent v1
implementation loop (2026-10-13/14). It is a plain-JavaScript orchestration script for the
Claude Code `Workflow` tool (`agent()`, `parallel()`, `pipeline()`, `phase()`, `log()`);
it is not a Node program. Launch it from a Claude Code session with:

```
Workflow({ scriptPath: "scripts/roadmap/m3-round.js",
           args: { repoDir: "<absolute main checkout>", repo: "johnymontana/better-cartography",
                   today: "YYYY-MM-DD", round: N, batch: 4, issues: "auto" } })
```

`issues: "auto"` makes a planner pick ready issues; `issues: [{number, hints}]` fixes the
batch. The round returns one record per issue (PR number, approval, deferred items, new
issues). Merging is deliberately outside the script: the orchestrator runs
`scripts/local-ci.sh <pr> [<pr>...]` and merges by hand (see `docs/m3-handover.md`).
Another coding agent without the Workflow tool can follow the same phases manually; the
prompts in the script are the specification of each role.
