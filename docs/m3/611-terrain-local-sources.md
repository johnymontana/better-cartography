# #611 — local terrain source authority and bounded benchmarks

This supplements the historical #328 evidence in `328-terrain-adapters.md`. Its
manifest-based `terrain_remote_input` guard and uncancellable 100M-cell agent
benchmark description are superseded by this change. No M3.1 activation, model,
16 GB hardware, human or full qualification acceptance is implied.

## Source behavior and shared APIs

`Session::validate_local_terrain_input(id, control)` resolves either a terrain
layer or a materialized generated vector's own `derived.input` sources. It uses
`carto_data::terrain::validate_local_elevation_sources`, which traverses the actual
source descriptors through the existing bounded acquisition parser: 4 MiB per VRT,
16 dependency levels and 4096 members. TIFF identification uses content, not suffix.
Saved dependency manifests are not authority for current linked descriptor content.
Missing/unsupported sources fail closed. No network resolver or credential provider
is consulted; remote source rejection is typed `TerrainReadError::NetworkRequired`.

Local contour/class rows return `denied prerequisite.network` before registering a
job for remote terrain roots, terrain-tile roots or nested remote VRT members, also
when reached from generated contour/class lineage. Ordinary local input workflows
remain supported; a URL appearing in a comment does not cause rejection.

A preflight cannot authorize later descriptor contents. Local contour/class worker
snapshots and the source-verification job therefore retain a rejecting URL resolver
through reopening. `TerrainResolver::local_only(package_dir)` is shared source
policy. `ContourSnapshot`, `ClassSnapshot`, `TerrainSourceCheck` and
`TerrainRenderCapture` accept an ephemeral `with_url_resolver`; that capture seam
is available for #506 to retain local authority through output preparation. Native
explicit source verification, including the public registered job wrapper, continues to use its existing default or explicitly supplied resolver. Missing or
changed local source verification retains its diagnostic/invalidation semantics.
Replayed idempotency keys report the original recorded outcome before source
preflight, without reopening a changed descriptor or starting another job.

This API covers strict terrain TIFF/VRT inputs. Generic RasterReader/image/tile
output and its broader local/remote authorization are #506's responsibility.
Exporting an already materialized vector does not reopen its terrain provenance.

## Benchmark bounds and cancellation

The agent row is version 2 because its accepted argument domain is narrowed
(ADR 0012). It defaults to 1024 × 1024, with both dimensions in 1..2048, tile size
in 1..1024 and at most 4096 tiles. Inclusive dimension/tile bounds are published in
the manifest and generated runtime JSON schemas; the Session job repeats validation
before admission. This bounds inline engine work without changing the standalone
CLI's explicit larger benchmark workloads.

The job registers an `on_cancel` callback sharing the executor's exact control.
`benchmark::run_with_control` checks cancellation before work, between tiles and
after completed-tile progress; source/kernel checks share the control. A cancelled
run returns no successful partial report. Registry cancellation can use the existing
controller without acquiring the engine mutex. The manifest now says cancellable.
The inline call still holds its engine mutex until the current kernel/read returns.
Work bounds do not prove a native responsiveness/latency target, classify all terrain
jobs or close #612; no foreign-process cancellation claim under #683 is made.

## Deterministic coverage

- `terrain_local_rows_check_generated_lineage_and_current_nested_descriptors_without_connections`:
  a real generated contour, HTTPS/tile lineage, disguised/nested VRT descriptor
  replacement with a stale saved local manifest, harmless URL comments and retained
  local generated input. A listening loopback socket is positively probed, drained
  and checked for zero connection attempts from the production local rows. Refusal
  changes neither revision nor job count.
- `terrain_local_worker_authority_is_retained_and_native_explicit_verification_works`:
  an actual TIFF acquired through the native explicit HTTPS resolver mapped to a
  controlled local HTTP server, native remote contour generation, local row
  denial and rejecting worker source/contour/class/render captures. The server
  records actual native reads and no new local-tool requests. Explicit native
  verification still reopens the recorded remote source successfully.
- `terrain_benchmark_bounds_and_registry_cancellation`: invalid sizes/tile counts
  rejected before job admission; schema maximums; cancellation from a second
  thread after exactly one completed tile; terminal `cancelled`, no partial report
  or revision, and a successful default CPU run reports 1024 × 1024 / four tiles.
- Existing terrain adapter, source verification, derived-vector, immutable capture
  and shared registry suites remain required regression coverage.

## Verification status

Source implementation on base `5169e978` at 2026-10-15. Immutable worktree build
caches were seeded. Formatting and `git diff --check` passed. Compilation, focused
runtime tests, strict workspace checks, independent review and exact-current-main
local CI remain pending; the shared build window is queued behind #331/#693/#506.
No app was replaced or launched by this issue's worker.

Independent source review by the #506 and #331 workers covered actual-descriptor
parsing, worker resolver retention, native default verification semantics,
idempotent replay and benchmark/schema behavior. Corrections include a unit-returning
progress callback, preserving the native public verification wrapper, early replay
before source traversal and benchmark capability version 2. Neither reviewer ran
builds or runtime tests. The #506 run-owned read-cancellation lease still needs to
be integrated around pre-job source traversal after that foundation lands; this is
an open implementation requirement, not an accepted Stop result.

## Source integration after accepted output/admission train

Rebased onto main `b8010812e2c3680884c518378902b9b0b9d91082`. The original
reviewed checkpoint is preserved by `codex/611-pre-b801-6181cf21`. Source conflict
resolution retains the accepted seven-row inline cancellation-discovery test
and all transitive-source tests, all shared preparation/extent exclusion rows,
and the existing render capture resolver path. The bounded benchmark v2 now
updates that discovery test to its actual cooperative between-tile Stop contract:
it still runs inline, another invoke cannot interrupt, and acknowledgement does
not prove physical completion. This supersedes the historical uncancellable
benchmark summary retained in #612 evidence.

Pre-job descriptor validation now leases its exact TerrainReadControl token to
the active AgentRunControl through the existing bounded read-cancellation slots.
This connects independent Stop before job registration, retaining the lease for
the whole validation call. Native non-agent reads keep the existing behavior.
This source integration has only a diff check; compilation, canonical schemas,
actual Stop/second-reservation ordering tests, full GPU/terrain tests and CI are
still pending. No executable or native result is claimed.

## Stop during pre-job descriptor validation

Source review of the integrated path found that source/mask verification's
diagnostic fallback also swallowed a cancelled terrain read. The shared preflight
now converts that exact cancellation to `SessionError::Cancelled` before the
fallback, so all four local job rows end with the typed cancelled outcome before
constructing a worker control or attempting job registration. Missing/changed
source failures still reach explicit verification's existing factual diagnostics.

Two source regressions use the production adapter, source acquisition parser,
private native resource admission and run Stop implementation:

- `terrain_preflight_stop_during_descriptor_reservation_starts_no_later_work`
  imports a real linked local VRT/TIFF, positively observes at least three
  descriptor reservations, then holds the next traversal's first native
  reservation callback. Each of contour generation, class generation, source
  verification and mask verification runs through `invoke_agent_controlled`.
  Independent Stop must cancel the exact leased token while the entered callback
  and its native/host byte ownership remain live. After explicit callback release,
  the call must return cancelled with one reservation total, zero job-admission
  callbacks, no new registry record, identical project/Undo/Redo identities and
  no change event. Both accounting ledgers must settle to zero on return.
- `terrain_preflight_cancellation_is_not_source_verification_diagnostics`
  starts with a cancelled descriptor control and no active run. This prevents a
  later run-registration guard from masking a swallowed adapter cancellation.
  Every row must return typed cancellation without a new job or project change.
  A separate missing local VRT control still completes explicit source
  verification with `ready: false` and nonempty factual diagnostics.

The injection seam is a private `cfg(test)` Session field for the exact preflight
control. It is neither global nor compiled into non-test builds, and it changes
no source resolution, parser or registration logic. Held callbacks use channels
with hang ceilings, never sleeps. Stop acknowledgement is expressly distinguished
from physical callback completion by the retained-byte assertions.

Direct `rustfmt --check --edition 2024 --config skip_children=true` on the four
changed Rust files and `git diff --check` passed. These were the only checks run
in this source-only handoff. Compilation, actual execution of these regressions, canonical generation,
independent source review and exact-current-main CI remain pending with the root
runtime coordinator. No passing runtime or native result is claimed here.
# Output integration follow-up — 2026-10-15

The first coordinated development compile at `77abcce1` failed before tests.
The #506 output path still referenced the old `terrain_remote_input` helper;
two race assertions referenced its removed error-string constant, and a benchmark
schema assertion used an unexported convenience path. The failed receipt is
`/tmp/m31-dev611-20261015-attempt01/receipt.json`; its Clippy log SHA-256 is
`eb235a1d236e69428ff9eac16e9aedbd50f8e62781bb20a9cd81030b60f30864`.

Local output preflight now uses the same `validate_local_terrain_input` path,
threading the caller's actual `MapExportControl` resource/cancellation token
through descriptor checks. The active run owns an independent cancellation lease.
Only typed `NetworkRequired` maps to the network-operation prerequisite;
cancellation, invalid/missing input and resource refusals propagate before job
admission. Export/preview workers still retain their rejecting resolver against
descriptor changes after preflight. The race regression captures both invocations
before changing a nested VRT, then requires both workers to refuse without a
connection or output replacement. No old manifest-only validator was restored.

Independent source review found no P1/P2 in this integration or its ownership
seams. Formatting passes; compilation, canonical generation, terrain/output/render
regressions, full CI and native checks remain pending this corrected source.
