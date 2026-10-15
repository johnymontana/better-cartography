# #611 — local terrain source authority and bounded benchmarks

## Coordinated development checks — 2026-10-15

The fourth coordinated development run passed formatting, strict workspace/all-target
Clippy, core and capability schema generation/checks, and all five selected runtime
commands. The logs record **156 passing test executions**, with zero failed or
ignored tests in the nonempty harnesses: 62 terrain adapters, seven terrain dependency
integration tests, 16 output tests, four render adapters, and `map_export::`'s six
FFI plus 61 Session tests. Zero-test/filtered-out workspace harnesses are excluded
from these counts. GPU and terrain fixtures were required; this is a focused
engineering result, not a full workspace/CI or native qualification run.

[The durable development record](611-development-check01.json) embeds all four
original receipts, verifies every referenced step-log hash, preserves the full
failure logs and records actual named test outcomes and nonempty harness results.
The successful tuple is:

- Base: `b8010812e2c3680884c518378902b9b0b9d91082`.
- Executed source: `9f4c2c7636461ad71c3e4cf3875cc8587ad65df0`.
- Canonical-schema head: `7504b34ad7846e692a8236a68c92d2f9c570e533`;
  its only change after the executed source is generated `schemas/capabilities.json`.
- Tested merge: `7f624421e31780da162e027a861a7a11b5175f69`.
- Tested tree: `cf3c2ed8cc7715dfaf709b1c35278d181df43fac`.
- Original successful receipt SHA-256:
  `968601009455f1a17411274700225f899bd1a68ebd9529b9bce94d0a60222b31`.

The successful runtime step logs have these SHA-256 hashes:

| Selected command | Actual passing tests | Log SHA-256 |
|---|---:|---|
| Terrain adapter filter | 62 | `85bd891dade014eb2821e91b2825947a8b9dafcf050fd7e0cddff91c4d14bdf1` |
| `--test terrain_dependencies` | 7 | `1edd28722721194496e603cc6478e233373a52344c55809a4b83b344694fb192` |
| `output::` | 16 | `1972b90a44231f33ae438ae900511f352dc459d363b9e5420b6f66ac2dfc3af6` |
| Render adapter filter | 4 | `4778acb1209e759f6cc6bd274cd35d3ad367cf83bf4d74372fb29ad80fbccb28` |
| `map_export::` | 6 FFI + 61 Session | `e30596d701ac9639cc1164aca35250b7e022fa04c7eb395b7a292dbcf9f26142` |

The earlier failures remain failed. Attempt 01 did not compile because output and
race-test callers still referenced removed helpers/constants and a schema test used
an inaccessible path. Attempt 02 stopped at strict Clippy's `err().expect()` test
expression. Attempt 03 passed lint and canonical checks, then recorded 60 terrain
adapter passes and one held-fixture timeout; no remaining configured runtime step
ran. That fixture wrongly assumed a terrain Job could enter controlled dispatch.
The correction preserved the preflight mechanism in an explicitly private unit and
added an actual public-dispatch refusal control, as detailed below.

The passing private preflight Stop unit proves cancellation of the exact leased
read token while the first native/host reservation remains held, no later read,
and accounting settlement after explicit callback return. It calls no authorized
domain handler, job registration or publisher. Separately, the actual controlled
public entry point refuses all four tested local terrain Job rows as
`unavailable pending-adapter`, owner `#44`, before acquisition or admission. The
retained `SAFE_JOBS` gate has not been widened. Individual controlled Terrain v1
publication and Stop coverage remain unmet under [#720](https://github.com/johnymontana/better-cartography/issues/720),
now a dependency of #328 and #691; neither a private unit nor a manifest entry
satisfies that gate.

Full `cargo test --workspace`, exact-current-main local CI, paired bindings/app and
native integration checks remain pending for this branch. No model execution,
actual 16 GB qualification, human acceptance or full-agent activation is claimed.
The historical pending statements below retain their original checkpoint meaning;
the selected results above supersede them only for the commands actually run.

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

Native/uncontrolled local contour/class rows return `denied prerequisite.network` before registering a
job for remote terrain roots, terrain-tile roots or nested remote VRT members, also
when reached from generated contour/class lineage. Ordinary local input workflows
remain supported; a URL appearing in a comment does not cause rejection. Controlled
agent terrain job dispatch still refuses these rows pending its publication audit;
the explicit guard limitation and separate read-preflight unit are recorded below.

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

The current source regressions distinguish private read-preflight mechanics from
public controlled job dispatch. The original held fixture incorrectly assumed
those job rows could already enter controlled dispatch; its failed run and the
corrected scope are recorded below.

- `terrain_preflight_unit_stop_during_descriptor_reservation_starts_no_later_read`
  imports a real linked local VRT/TIFF, positively observes at least three
  descriptor reservations, then holds the next traversal's first native
  reservation callback in the production `remote_layer` read preflight. A private
  test setup attaches the actual Session-owned run control; it calls no domain
  handler, registration or publisher and grants no dispatch authority.
  Independent Stop must cancel the exact leased token while the entered callback
  and its native/host byte ownership remain live. After explicit callback release,
  the preflight must return typed cancellation with one reservation total and
  both accounting ledgers settled to zero. This is read-unit coverage, not an
  end-to-end controlled terrain job or late-publication result.
- `terrain_controlled_job_rows_refuse_before_preflight_pending_publication_audit`
  calls the actual public `invoke_agent_controlled` for contours, classes,
  source verification and mask verification with a full-scope control. All four
  must return `unavailable pending-adapter`, with the engine's retained `#44`
  owner string, before any preflight resource/job-admission callback or job.
  Project/Undo/Redo identities and change events remain unchanged. Full scope
  does not waive controlled job publication requirements.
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

Direct rustfmt and diff checks passed in the source-only handoff. Coordinated
development attempts and their limits follow; no full-CI or native acceptance
is implied by that static checkpoint.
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

## Held-preflight fixture correction after development attempt 03

Root's third coordinated development attempt passed strict workspace/all-target
Clippy and canonical schema checks. The terrain adapter filter passed 60 tests,
including all four pre-cancelled uncontrolled adapters, then the original held
fixture timed out after 30 seconds waiting for its first reservation. The real
VRT positive baseline had reached at least three reservations; the worker's
early outcome was not reported, and its unused Host sender kept the channel open.

The failed evidence remains unchanged:

- `/tmp/m31-dev611-20261015-attempt03/receipt.json`, SHA-256
  `4268383d9ece8d9b766a41dc175bfdf4dd164ad0d223242f3203830c319dca2a`.
- `/tmp/m31-dev611-20261015-attempt03/terrain-adapters.log`, SHA-256
  `3a69f12a4932c8f868f2c336bc866e02df24b38f675d7b55cf5010c3edb1d8a5`.

Source inspection identified the fixture error: `guard_agent_dispatch` permits
job rows only through `SAFE_JOBS`, which currently contains the four audited
export rows. All four terrain job rows return `unavailable pending-adapter`,
owner `#44`, before their handler or policy preflight. A full dispatch scope does
not alter that separate publication gate. No `SAFE_JOBS` entry, handler bypass or
generic job authority was added to make the fixture pass.

The revised held case is explicitly a private production read-preflight unit.
Its one event channel reports either actual reservation entry or the worker's
actual early result, so an early refusal cannot hide behind another timeout.
The worker retains the linked fixture directory until it returns. All exact
token, held native/host accounting, explicit release, no second reservation and
typed cancellation assertions remain. Vacuous late-job/publication assertions
were removed from this read-only unit. A separate public-dispatch regression
records the current refusal and no-effect behavior for all four rows.

The existing pre-cancelled uncontrolled adapter and missing-source diagnostic
controls remain unchanged. Controlled terrain publication/registration and its
end-to-end Stop/late-effect acceptance remain unmet under #328/#691; the retained
`#44` diagnostic string is not a request to reopen that historical issue. The
output path's separately audited controlled read preparation remains separate.

This correction is source-only; direct rustfmt and diff checks pass. The renamed
unit and new guard test are referenced by all four manifest rows, so canonical
capability generation/checking must run again. Independent source review, actual
execution, remaining terrain/output/render regressions, required workspace
checks and exact-current-main CI are still required. No new runtime result is
claimed, and the previous timeout is not relabeled a pass.
