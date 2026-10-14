# #592 Registry snapshot for admission reconciliation

This is the engine plumbing used by the resource coordinator's admission
reconciliation, not a second scheduling policy. The Swift coordinator owns
admission decisions, pending limits, reconciliation and FIFO release.

Before its admission callback, each registry allocates a job UUID and supplies
`JobAdmissionIdentity { registry_id, job_id }`. An admitted/held registration
inserts the exact job ID. The FFI callback's `JobAdmissionRequest` adds
`registryId` and `jobId`, so identical labels, operations and keys cannot be
confused during reconciliation.

The host-only `Engine.jobAdmissionSnapshot()` reads the current registry under
its own mutex, outside the engine mutex. It returns:

```text
JobAdmissionSnapshot { registryId, sequence, closed, jobs: [JobAdmissionEntry] }
JobAdmissionEntry { job: JobRecord, held: Bool }
```

Live records come first in registration order, followed by retained terminal
records in terminal order. Terminal records are never reported as held.
`sequence` is the registry's latest event sequence, including events whose
observer delivery has not occurred. No journal IO, cross-process records,
terrain-controller reconciliation or observer delivery runs while snapshotting.
The API is explicitly excluded from model-callable capability coverage.

The caller must query outside bridge/admission locks because the registry may
be waiting inside an admission callback. Absence only answers for a request
with the same `registryId`; a replaced registry cannot erase an old grant.
Consumers also compare sequences when applying a snapshot after newer events,
and revalidate a per-candidate local mutation epoch. A hold release changes
`held` without emitting an event, so equal event sequences cannot justify
overwriting a local release/in-flight transition with an older held snapshot.
The existing `unknown_effect` close record does not attest that already-started
work stopped; this API makes no such assertion.

## Regressions and verification

- A real registry blocks its first observer callback, then registers a held job
  and starts an admitted job with identical request metadata. The public FFI
  snapshot sees all three exact identities and their actual hold/running state
  while the engine mutex remains held. A cancelled held job becomes a terminal
  non-held snapshot entry, and the sequence advances.
- An admission callback is gated while registration owns the registry mutex.
  A concurrent snapshot blocks until insertion, then returns the exact held
  record while the engine mutex remains held. It never observes a granted but
  not-yet-inserted request as absent.
- Replacing a quiescent session changes registry identity, retains the old
  registry's identity and reports it closed, with its completed record.
- The existing two-engine journal regression now asserts that the host snapshot
  excludes the other engine's running export, though ordinary `jobList` sees it.

Local checks from base `d8cd931`, with `CARGO_INCREMENTAL=0`: focused snapshot
regressions 3 passed, 0 failed; full engine workspace 1,708 passed, 0 failed,
8 ignored with GPU required. Format, strict workspace Clippy, schema/manifest
generation checks, local-only and deployment-target guards passed. The full
suite requires loopback HTTP fixture servers; an initial sandbox bind denial
was followed by a successful authorized run.

Swift fixture request constructors carry explicit test registry and job IDs.
Fresh bindings, Swift reconciliation, local CI on the merge tree and native
checks remain the integration PR's gates; this engine subcommit alone does not
complete #592.
