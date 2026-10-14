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
