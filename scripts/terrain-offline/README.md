# Process-scoped offline QA launcher

The launcher was executed for #476 with successful loopback controls, explicit
EPERM and same-PID verified QA launches; see the
[artifact-scoped receipts](../../docs/qa/terrain-local-input-evidence/confinement.json).
That is confinement evidence, not whole-issue acceptance. Run only in the
root-owned native QA slot, after the current QA app has been closed normally.
It never edits map packages, clears caches, drives the GUI or changes global
network/PROJ settings.

```sh
python3 scripts/terrain-offline/launch.py --execute \
  --app '/tmp/m2-311-native/Better Cartography M2 Authoring QA 3.app' \
  --binary-sha256 EXACT_RECORDED_LAUNCHER_SHA256 \
  --artifact-receipt ABSOLUTE_ACCEPTED_BUILD_RECEIPT_JSON \
  --proj-data ABSOLUTE_PRIVATE_PROJ_DIRECTORY \
  --out NEW_ABSOLUTE_RECEIPT_DIRECTORY
```

`--proj-data` is optional for the ordinary offline run. For the missing-resource
test, supply the private exact copy described in
[the native procedure](../../docs/qa/terrain-local-input-integrity.md). The tool
refuses this option for a bundled runtime, where its private bundle resources
must instead be used. The existing QA bundle identifier is required. The operator
must reconcile the supplied build receipt's source/profile/library/kernel hashes
against actual artifacts; parsing its JSON alone does not prove its contents.

The launcher first opens a loopback-only ephemeral listener and proves that an
unconfined numeric-address connection receives its fresh nonce. It then invokes
`sandbox-exec` with the saved `(deny network*)` profile. The confined Python
process attempts the same connection and requires explicit `EPERM`/`EACCES`;
DNS failure, timeout and connection refusal cannot count. It closes the probe
socket, writes the result, and uses `execve` to become the QA executable **without
changing PID**. The parent verifies that same live PID's executable path through
the SDK's public `proc_pidpath` API, and checks profile/executable hashes again.
No socket/listener descriptor is passed to the app.

The installed macOS SDK `sandbox-exec(1)` describes profile application before
executing the command; `sandbox(7)` documents inheritance by new processes. These
are the local mechanism references, not evidence that the deprecated facility
works on this particular OS. Only the actual successful positive control,
explicit denied probe and verified app PID/path establish this run's confinement.
An unsupported mechanism or unverifiable identity remains unqualified.

`QA_LAUNCHED` prints its PID and `confinement_verified`. Require `true` before
beginning the native matrix. The tool then waits for normal app exit, retaining
stdout/stderr and a terminal receipt. Use CUA for all subsequent native actions
and Quit. Do not start an additional app through Launch Services; recheck its
actual PID/path if ownership is uncertain. Errors retain `launcher-error.json`;
there is no automatic retry or force-quit. If observation fails after launch,
root must inspect/close that owned app before another attempt.

This is **only confinement evidence**. Separately record source/settings hashes,
actual removal or absence of disposable caches, cold restart, visible recomputed
Final, Save As/reopen, PNG/GeoTIFF/SVG equivalence and the non-destructive negative
tests. A confined process showing an old image is not offline acceptance.

Since #518 the confinement core (profile, loopback positive control, same-PID
denial probe, exec, receipt) lives in [`scripts/sandbox/confine.py`](../sandbox/confine.py),
shared with the agent launcher in [`scripts/agent-offline/`](../agent-offline/README.md).
This launcher's options, checks, error messages, `QA_LAUNCHED` line and receipt files
are unchanged; `launch-plan.json` gains three additive keys: `arguments` (empty here),
`environment` (`PROJ_NETWORK=OFF`, plus `PROJ_DATA` when given) and `confine_sha256`
(the hash of `confine.py`, next to the existing `launcher_sha256`).
