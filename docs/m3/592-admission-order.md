# #592 Admission ordering and bounded render holds

Admission sequence and time are stamped under the shared admission lock. Each
bridge publishes the minimum sequence of both pending and observed held work.
The actor releases the oldest request across documents even when callbacks
arrive C before B. Returning to normal pressure preserves the same order.

A delayed callback does not attest a vanished job. After five seconds the bridge
reads the engine's coherent own-registry snapshot on a utility queue, outside
bridge/admission and actor locks. Registry UUID and job UUID match the exact
request. An unchanged local mutation epoch and a non-stale engine sequence are
required before applying it. A hold release changes the local epoch without
requiring an engine event. Thus an older held snapshot cannot undo a newer
release even when both snapshots have the same event sequence.

Matching open-registry absence can remove registration bookkeeping and wake the
next request without inventing a terminal job event. Already-running and held
work retain their counts. Closed or replacement-registry absence never proves
completion. Failed hold release triggers the same reconciliation; it cannot
silently release the next export while the first is actually running. Pending
registration capacity is 64 per bridge; overflow refuses new work and retains
all granted work. Terminal sequence/epoch tracking is bounded separately.

At warning pressure or serious thermal state, visible terrain may initially
hold exports/imports. The oldest request becomes eligible after one second of
render-only blocking, even with continuous render progress. Exports/imports
remain serialized. Critical pressure still refuses work; this bound never
cancels visible rendering or changes its quality/profile. #639 owns actual
native byte reservations, which remain an independent resource bound.

## Verification

The focused native Xcode run passed **50 tests in five suites** against fresh
generated engine bindings. Regressions cover reversed document callback order,
normal-pressure recovery, proven-absent registration, delayed live/held records,
closed/replaced registry identity, pending saturation, failed release of an
already-running export, stale snapshot versus local release, and the one-second
render hold. These policy tests use fake pressure/thermal sources; they do not
claim hardware qualification. The three actual FFI snapshot regressions and GPU
workspace checks are recorded in `592-registry-snapshot.md`.

Removing only the per-candidate epoch guard made the actual ten-test admission
suite fail with two assertions in the stale-held-snapshot regression. The source
was restored in a `finally` block. The full Xcode scheme then passed **156 native app tests and 308 CartoAgent
tests**, against the candidate checkout and actual generated bindings. This
checkout predates #588/#603/#613 integration; a fresh integrated merge-tree
receipt remains required before merging. Actual 16 GB hardware is
unavailable and remains an unmet qualification gate under #509.
