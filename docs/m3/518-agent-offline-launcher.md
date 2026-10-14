# #518 Network-denied launcher for agent probe and runner runs

## What shipped

- `scripts/sandbox/confine.py` (new, importable): the confinement core moved verbatim from
  `scripts/terrain-offline/launch.py` (`PROFILE`, `sha`, `save_new`, `probe`, `denied`,
  `process_path`, the nonce listener, positive control, `sandbox-exec` launch, same-PID
  path check and receipt), parameterised by `LaunchSpec(binary, bundle_id, arguments,
  environment, out, entry, event, extra_plan)`. Public functions: `require_host`,
  `inspect_bundle`, `refuse_running` (now ignores the launcher's own PID), `launch` (returns
  the child PID; `SystemExit(1)` when unqualified or nonzero), `probe_and_exec`,
  `main_probe_and_exec`. `SANDBOX_EXEC` and `PGREP` are module constants tests patch.
- `scripts/terrain-offline/launch.py`: now a thin wrapper. Same docstring, options,
  `--execute` requirement, check order, error messages, `QA_ID`, `QA_LAUNCHED` line and
  receipt files. `launch-plan.json` gains three additive keys: `arguments` (`[]`),
  `environment` (`PROJ_NETWORK=OFF`, plus `PROJ_DATA` when given; previously set inside
  `probe_and_exec`) and `confine_sha256`. README: one appended paragraph.
- `scripts/agent-offline/launch.py` (new) with `probe` and `exec` subcommands, and its
  README. `probe` builds
  `[binary, -AgentProbe, <which>, (-AgentProbeModels, <dir>)?, -AgentProbeExit, YES, <package>]`;
  `exec` passes the arguments after `--` verbatim (`--binary` for an executable outside a
  bundle, `bundle_id` then `null`). Any `--which` string is accepted (#561 adds
  `coordinator`); the probe log's `probe.unknownSelection` judges it. Extra receipt files
  `build.json` and `probe-log.json`; the default receipt directory is
  `<log-dir>/agent-launch-<UTC stamp>`, beside the probe logs. A `probe` run is qualified
  only when confinement is, the app exits 0, and its log (found by PID,
  `agent-probe-*-<pid>.jsonl`) has `network.loopback` `EPERM` / `networkDenied: true` and
  reaches `probe.done`.
- Tests (no app launched): `scripts/tests/test_sandbox_confine.py` (11),
  `scripts/tests/test_terrain_offline_launch.py` (6), `scripts/tests/test_agent_offline_launch.py`
  (10). The end-to-end cases replace `sandbox-exec` with a shell script that writes a
  same-PID `EPERM` probe (and, for the agent case, a probe log named after `$$`).

## Verification

- `python3 -m unittest discover -s scripts/tests -v`: 91 tests, OK (64 before the 27
  new ones).
- M2 compatibility: `python3 scripts/terrain-offline/launch.py` with no arguments and with
  `--help` prints byte-identical usage to the pre-change script (diffed). A mock run of the
  old and new scripts against the same fake QA 3 bundle (fake `sandbox-exec`, patched
  `proc_pidpath`) produced the same nine receipt files, the same `launch-argv.json` shape,
  the same `QA_LAUNCHED` keys, `confinement_verified: true` for both, and plan keys differing
  only by the added `arguments`, `environment`, `confine_sha256`.
- Dry run: `python3 scripts/agent-offline/launch.py probe --which all --package /tmp/i518.bcarto`
  printed the child argv and receipt directory and wrote nothing.
- Real run, 2026-10-14, on the M3 Max (macOS 27.0.1), Mac idle, no other instance running,
  no GUI input. Debug app built in the #518 worktree from the seeded cache (`make bindings`,
  `make app`: BUILD SUCCEEDED) at `a60df7c`; package as #41 did:
  `carto new /tmp/i518.bcarto --name Demo --crs EPSG:8857`, `carto add` of the 110m
  countries and populated places. Then

  ```sh
  python3 scripts/agent-offline/launch.py probe --which all --package /tmp/i518.bcarto --execute
  ```

  printed `AGENT_LAUNCHED` (pid 50401, `confinement_verified: true`) and, after the app
  exited 0 about five minutes later, `AGENT_DONE` with `probe_log_verified: true`; exit 0.
  Receipt: [`docs/qa/agent-offline/518-network-denied-all/`](../qa/agent-offline/518-network-denied-all/)
  (home directory written as `~`; `build.json` records `com.bettercartography.app` 0.2.0 (2),
  `git_head` `a60df7c`, clean). Positive control received its nonce; `confined-probe.json`
  is errno 1 (`EPERM`) from pid 50401, the same PID `proc_pidpath` then showed as the app.
  Probe log: [`docs/qa/agent-providers/20-518-network-denied-all.jsonl`](../qa/agent-providers/20-518-network-denied-all.jsonl),
  verbatim, SHA-256 `906bb128…ffad9` (as in `probe-log.json`), 44 lines,
  `network.loopback` `{"errno":"EPERM","networkDenied":"true"}`, `probe.done` logged.
  `launcher_sha256` and `confine_sha256` in the plan equal the committed files.
  `a60df7c` was main `28cc463` plus the launcher commit; the branch was then rebased onto
  `1a1a858` (#561, #568), which changes neither script, so the hashes still match. The
  empty `stdout.log` and `stderr.log` are force-added (`*.log` is gitignored).

Observations from that log, outside #518's scope and not used as its evidence: both MLX
entries report `install.state` `installedUnverified` (profile `none`) where log 11 had
`verified` (`qwen3-4b-pair`), although they loaded and generated; and the system model's
`generation.typedRead` failed with `contextExceeded` where logs 02 and 11 succeeded. The
store and the system model are shared with other work on this Mac, so neither is attributed
here.

## Deferred

- The `exec` path is covered only by tests with a stub binary: the #331 headless executable
  does not exist yet.

## Contract deviations

- `launch(spec)` returns the child PID (the contract says `-> int`), which the agent launcher
  needs to find the PID-named probe log.
- The launcher prints two lines: `AGENT_LAUNCHED` (from `confine.launch`, at the same-PID
  check, like `QA_LAUNCHED`) and `AGENT_DONE` after the child exits, which carries
  `probe_log_verified`. The probe log is complete only after exit, so it cannot be on the
  first line.
- `launch-plan.json` of agent runs also carries `command` and `log_dir` (through
  `extra_plan`).
- `inspect_bundle` has an extra keyword `path_error` so the M2 wrapper keeps its
  `QA executable path/hash mismatch` message for an executable outside the bundle.
