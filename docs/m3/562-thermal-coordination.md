# Thermal scheduling input (#562)

The production `AgentResources` coordinator uses `SystemThermalStateSource`, which
seeds from `ProcessInfo.thermalState` and observes
`ProcessInfo.thermalStateDidChangeNotification`. Memory and thermal levels remain
separate in admission snapshots, coordinator snapshots, events and recovery reasons.
Unknown future thermal levels conservatively map to serious.

Nominal and fair retain existing scheduling. Serious refuses new background model
leases, generations and reservations and serializes further exports/imports using
the existing warning-pressure admission policy. Critical also cancels existing
background generations. User-request and visible-UI work remain active; this policy
never changes a selected model, resource profile or terrain quality tier. Recovery
offers local choices and explicit retry; retry while heat persists still refuses.

Thermal notifications bypass the model-loading gate. Admission rechecks inside the
gate and after loading prevent a delayed background request from starting generation
after heat rises. An already admitted model load can finish and retain its weights,
but returns no new background lease. The coordinator emits the completed load and
keeps its reservation so accounting remains truthful.

Notification callbacks can arrive concurrently. Reading the current thermal state,
updating it and publishing its event share one mutex transaction, preventing a stale
nominal callback from overwriting a later critical callback. The observer is removed
on deallocation and does not retain its source.

## Validation

On this Apple M3 Max, 64 GiB, macOS 27.0.1 Mac, the eight deterministic thermal tests
cover all levels, local refusal/retry, generation priorities, selected-model and
profile preservation, heavy-job serialization, delayed loading, observer lifetime,
and concurrent notifications. These use injected thermal inputs; they establish
policy behavior, not measured thermal qualification.

Full hostless `xcodebuild test` passed: 156 native tests and 298 CartoAgent tests
(454 total). Log: `/tmp/bcarto-562-final-app-tests.log`, completed October 14, 2026.
The concurrent-notification test was also run with the old unlocked callback body:
it failed on stale nominal after critical. Restoring the fixed body passed the full
suite. Negative-control log: `/tmp/bcarto-562-race-negative.log`.

Measured thermal behavior remains #509. The actual 16 GB qualification is explicitly
unmet because no such machine is available; this implementation does not waive it.
The separate cross-engine ordering and render delay contract remains #592.
