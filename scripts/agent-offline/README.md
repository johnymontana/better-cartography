# Network-denied agent runs

`launch.py` runs the debug app's provider probe (`-AgentProbe`, #41), or any other
executable such as the #331 headless runner, under the same `(deny network*)`
confinement the M2 terrain launcher uses. The core is shared:
[`scripts/sandbox/confine.py`](../sandbox/confine.py) (#518). Only local inference is
involved; nothing here downloads anything, so there is no `-AgentProbePrepare` option:
install models first with an unconfined `-AgentProbePrepare YES` run or the app.

```sh
make app   # the debug app, app/build/Build/Products/Debug/Better Cartography.app

# Dry run: print the child argv and the receipt directory, launch nothing, write nothing.
python3 scripts/agent-offline/launch.py probe --which all --package /tmp/map.bcarto

# The real run: launches the GUI app for several minutes; run it on an idle Mac.
python3 scripts/agent-offline/launch.py probe --which all --package /tmp/map.bcarto --execute

# Any executable, arguments after `--` passed verbatim (the #331 runner, when it exists).
python3 scripts/agent-offline/launch.py exec --binary PATH --execute -- ARGS...
```

`probe` options: `--app` (default the debug build above), `--bundle-id` (default
`com.bettercartography.app`, checked against `Info.plist`), `--binary-sha256` (verified
when given; the hash is always recorded), `--which` (any selection: `system`,
`mlx-text`, `all`, `coordinator`…; the probe log's `probe.unknownSelection` judges it),
`--package` (must exist), `--models` (`-AgentProbeModels`), `--log-dir` (default
`~/Library/Application Support/Better Cartography/Diagnostics`, `ProbeLog.defaultDirectory`),
`--out` (default `<log-dir>/agent-launch-<UTC stamp>`, so the receipt sits beside the probe
log; must not exist) and `--execute`. The child argv is
`[binary, -AgentProbe, <which>, (-AgentProbeModels, <dir>)?, -AgentProbeExit, YES, <package>]`
with `PROJ_NETWORK=OFF` added to the ordinary environment. `exec` takes `--app` or
`--binary` (no `Info.plist` check; `bundle_id` recorded as `null`) and passes everything
after `--` verbatim.

## What qualifies a run

As in [the M2 README](../terrain-offline/README.md), never the mechanism's presence:
an unconfined loopback positive control that receives a fresh nonce, an explicit
`EPERM`/`EACCES` for the same connection from the confined Python process, then `execve`
into the verified executable **without changing PID**, which the parent checks through
`proc_pidpath`. The probe log is named after that PID
(`agent-probe-<stamp>-<pid>.jsonl`), so the launcher finds it without guessing. A `probe`
run is qualified only when confinement is, the child exits 0, and the log's
`network.loopback` entry says `errno: EPERM`, `networkDenied: true` and the log reaches
`probe.done`. An `exec` run qualifies on confinement and exit status, and on its probe log
too when it writes one under `--log-dir`.

Printed lines: `AGENT_LAUNCHED` (`pid`, `confinement_verified`, `receipt`) once the
same-PID check is done, then `AGENT_DONE` (`pid`, `confinement_verified`, `probe_log`,
`probe_log_verified`, `receipt`) after the child exits. Exit status 1 when anything is
unqualified. There is no retry, termination or GUI input; quit a stuck app with its
native UI.

## Receipt

The M2 files: `deny-network.sb`, `positive-control.json`, `launch-plan.json`,
`launch-argv.json`, `stdout.log`, `stderr.log`, `confined-probe.json`,
`app-confinement.json`, `terminal.json` (`launcher-error.json` on failure). Plus:

- `build.json`: `bundle_id`, `version` and `build` from `Info.plist`, `git_head` and
  `git_dirty` of the checkout holding the launcher.
- `probe-log.json`: `path`, `sha256`, `lines`, `loopback` (`errno`, `networkDenied`),
  `done`, `qualified`.

`launch-plan.json` has the M2 keys, the three added by #518 (`arguments`, `environment`,
`confine_sha256`), and `command` and `log_dir`.

For evidence, copy the receipt to `docs/qa/agent-offline/<run-name>/` and the probe log to
`docs/qa/agent-providers/<nn>-<issue>-<name>.jsonl`, writing home paths as `~`.
