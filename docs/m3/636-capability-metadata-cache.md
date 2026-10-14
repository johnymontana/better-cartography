# #636 — immutable capability metadata cache

## Problem and production change

`Engine.capabilitiesJson` serialized the complete immutable compiled manifest on
every read. `Engine.describeCapability` rebuilt argument schemas, reparsed embedded
schema definitions and serialized the complete description again for every tool
catalog. Parallel Swift package tests exposed existing memory-pressure assertion
timeouts even with new runner tests excluded; isolated pressure tests and a
hostless Xcode suite passed. Release speed alone is not a responsiveness contract.

Rust now owns process-wide immutable manifest JSON/value/text and lazily initialized
per-production-row description/schema/text cells. FFI returns fresh owned strings
from the cached text. CLI and session readers retain their owned JSON interface;
mutating returned JSON cannot change another reader's metadata. No document,
revision, policy, provider, runtime availability or mutable host state is cached.
A newly compiled engine process gets its new compiled manifest/schema definitions.

Only the exact static production row pointer uses production schema and validator
caches. Custom/test rows sharing an id/version build and validate their own shape,
without poisoning production metadata or borrowing its validator. Definitions stay
owned and immutable inside each compiled description. There is one metadata cell
per compiled manifest row, initialized independently when first requested.

The runner's asynchronous first-catalog preparation in #637 remains required:
a process-cold catalog still performs real schema work, and Stop must remain
observable while it waits. This cache does not replace revocable admission or
claim that native/engine effects already issued can be rolled back.

## Regression evidence

- The compiled manifest's cached owned value and minified text equal the original
  serialization exactly. Mutating a returned operation summary/units has no effect
  on another reader.
- Every production row's cached argument schema, description and text equal the
  uncached builder exactly. Mutating returned properties, nested definitions or
  capability identity does not affect the production result; unknown ids retain
  their previous absence/error behavior.
- Fresh cache instances start cold. Eight concurrent readers initialize one
  manifest value/text and one real `layer.style.set` schema/description, with the
  same stored allocation identities for every reader. Only the requested row cell
  initializes. Ten thousand warm reads reuse those same allocations. Informational
  debug measurements were 183.541 microseconds for manifest reads and 2.379625
  milliseconds for style-description reads; these are reuse evidence, not a
  machine-independent latency budget or model/hardware qualification.
- Custom rows sharing two production ids are checked in both orders against real
  production validation. Their schema/validator accepts only their custom field,
  while production keeps its original schema and cached validator identity.
- Eight independent real Engine documents repeat the FFI metadata reads, mutate
  their owned parsed description and verify the exact original JSON/text remains.

These Rust receipts were measured on base d8cd931 plus the cache change, before
a clean rebase onto verified CI11 main 3485c85. The rebased code has no conflict
and requires its current exact-merge CI gate.

Focused session metadata regressions: **5 passed**, zero failures. Required
`cargo fmt --all --check` and workspace clippy with `-D warnings` pass.
GPU-required full workspace tests pass: **1711 passed**, zero failures, **8 ignored**
(**1719 total**), including the public FFI regression. Exact-merge local CI and the
integrated Swift/Xcode responsiveness checks remain required before merging.
