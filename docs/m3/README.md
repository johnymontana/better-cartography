# M3 per-issue evidence

One file per issue, `<issue>-<slug>.md`, written by the pull request that implements it:
what shipped, exact verification commands and results, native check steps, deferred items
and contract deviations. `docs/m3-status.md` is the index and is updated when pull requests
merge, not from feature branches, so that concurrent branches never edit the same lines.
