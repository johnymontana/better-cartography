# #325 Shared resource coordinator — evidence

Branch `issue-325-agent-resource-coordinator`. Scope after the 2026-10-13 amendment: the
coordinator interface and implementation. Measurements, 16 GB runs and latency targets
are #509's; the targets and #329's run budgets ship here only as stored per-profile data.
ADR 0012 "Jobs and cancellation (#497)" carries the dated #325 amendment for the FFI
addition.

## What shipped

- Engine FFI (`engine/crates/carto-ffi/src/jobs.rs`, appended after `run_svg`):
  `JobAdmissionRequest` record, `Admission` enum (mirrors `carto_session::Admission`), the
  foreign callback trait `JobAdmission` adapted by `AdmissionRelay`, `Engine.set_job_admission`
  (kept across sessions: `replace_session` re-installs it beside the job observer) and
  `Engine.release_job` (registry only, no engine lock). `lib.rs` gains the
  `job_admission` field, its initialiser and the re-install line, nothing else. Both
  exports are EXCLUDED plumbing in `capability_tests.rs`. `JobRegistry`, the CLI and the
  terrain scheduler are unchanged.
- CartoAgent `Sources/CartoAgent/Coordination/`:
  - `MemoryPressureSource.swift`: `MemoryPressureLevel`, the `MemoryPressureSource`
    protocol, `SystemMemoryPressureSource` (`DispatchSource.makeMemoryPressureSource` for
    normal/warning/critical, `task_info(TASK_VM_INFO).phys_footprint`),
    `FakeMemoryPressureSource`.
  - `ResourceProfile.swift`: `LatencyTargets`, `RunBudgets`, `ResourceProfile`
    (`memory-16gb`: one resident model; `memory-higher`: two), `select(physicalMemoryBytes:)`
    (≤ 17 179 869 184 → 16 GB; a selection key only, never "available RAM"),
    `forProcess(...)` (`-AgentResourceProfile <id>` override; a stored profile of the same id
    replaces the built-in values), `ResourceProfileStore` (`<Models>/resource-profile.json`,
    atomic like `ProfileStore`). `engineTerrainLedgerBytes` records the engine's 512 MiB
    terrain ledger as data only.
  - `Reservation.swift`: `WorkPriority`, `ResourceKind`, `ReservationRequest`,
    `Reservation`, `RecoveryChoice`, `ResourceRefusal`, `EvictionReason`, `ModelLease`.
  - `CoordinatorEvent.swift`: `CoordinatorEvent` (the feedback contract #45/#507/#329
    render), `CoordinatorSnapshot`.
  - `ResourceCoordinator.swift`: the actor. Model acquisition (coalesced through one
    load/evict gate), eviction only of models whose leases are all less important than
    the request, cancellation of their less important generations, a bounded wait
    (`targets.schedulingResponse`) and then `unload()`; refusal with typed local choices
    otherwise. Automatic weight reservations from `ModelIdentity.weightsBytes` (system
    model: 0). A declared-reservation ledger with total, weights and KV-cache budgets.
    Pressure: warning refuses new background work and holds further exports/imports while
    one runs; critical cancels background generations, unloads models without leases,
    never touches `.userRequest`/`.visibleUI` work, emits `.recoveryRequired`; reload only
    on `.retry`. `nonisolated cancel(_:)`. `unload(reference:)` for the model manager.
    `resolve(_:choice:)` applies a chosen recovery; `.useProfile` is the caller's.
  - `EngineJobBridge.swift`: `JobControl` (+ `extension Engine: JobControl`),
    `AdmissionSnapshot`, the pure `AdmissionDecider`, and `EngineJobBridge` (the engine's
    `JobObserver` and `JobAdmission`; decides under the registry lock from a shared
    snapshot, forwards through one ordered queue, `add(observer:)` for #329, `cancel(jobID:)`
    straight to `Engine.cancelJob`, `detach()`).
- `scripts/check-agent-local-only.sh` scans `Coordination/` (cloud/download patterns and the
  installer-type check).
- Probe: `Probe/CoordinatorProbe.swift` (`-AgentProbe coordinator`, dispatched by two lines at
  the top of `ProviderProbe.run`). It uses its own coordinator over a merged system + forced
  pressure source (a debug probe only; the app's process-wide coordinator is untouched).
- App: `app/Sources/Agent/AgentResources.swift` (the process's `ResourceCoordinator` on the
  selected profile with `SystemMemoryPressureSource`; `modelManagement()` wires
  `ModelManagement.live(unload:)` to `coordinator.unload(reference:)`); `MapDocument`
  attaches its engine in `makeWindowControllers` and detaches in `close()`.

Policy invariants (for #329, #70 and the UI): a loaded provider is unloaded only after
every tracked generation on it ended; a `.userRequest`/`.visibleUI` generation is never
cancelled by pressure or by a lower- or equal-priority acquisition; the selected model
profile and terrain quality tiers are never changed by the coordinator; memory is pressure
plus declared reservations; one coordinator per process (the debug probe excepted), one
bridge per `Engine`.

Facts recorded for the PR text: mirrored terrain renders are inserted by
`reconcile_terrain_jobs` without `admit`, so the admission hook never sees them; the
coordinator observes them and cancels them through `Engine.cancelJob`. The engine's
`process_terrain_budget` (512 MiB) is not FFI-exposed; it is profile data only.

## Verification (this Mac: Apple M3 Max, 64 GB, macOS 27.0.1, Xcode 27.0)

From `engine/`:

- `cargo fmt --all --check` — clean.
- `cargo clippy --workspace --all-targets -- -D warnings` — clean.
- `cargo test -p carto-ffi -- jobs` — 7 passed (3 new:
  `admission_hook_holds_an_export_until_release_job`,
  `admission_hook_refuses_and_an_inline_hold_is_refused`,
  `admission_hook_survives_session_replacement`).
- `cargo test -p carto-session -p carto-ffi -p carto-cli -- capabilit` — all passed
  (manifest completeness with the two EXCLUDED rows).
- `cargo test --workspace` — every suite ok, no failure.
- CLI smoke: `carto new /tmp/i325.bcarto --name Demo --crs EPSG:8857`, `add` of
  `ne_110m_admin_0_countries.geojson`, `render --out /tmp/i325.png` (looked at: the Equal
  Earth world map), `export -o /tmp/i325.svg`.

From the repository root:

- `make bindings` — ok; `make app` — `BUILD SUCCEEDED`; `make app-test` — `TEST SUCCEEDED`
  (both test runs passed).
- `xcodebuild … test -only-testing:CartoAgentTests/ResourceCoordinatorTests` — 23 tests
  passed, three consecutive runs (16 GB serialization order, higher profile keeps both,
  eviction cancels background first, equal-priority user generation refused with
  choices and waited for, visible UI outranks a user lease, removal unload, provider
  replacement, failed load with local choices only, stale leases, critical pressure with
  no automatic reload, warning, reservation ledger, weight reservations, the
  `AdmissionDecider` table (8 cases), bridge hold/release on terminal event and on normal
  pressure, refusal at critical and detach, wait-for-job, a 200-iteration alternating
  text/vision stress with random cancels, profile selection boundary, stored profile round
  trip, pressure source).
- `scripts/check-agent-local-only.sh` — `agent local-only guard: ok`.

Native probe (debug build, the machine idle, no GUI driven):
`open -W -n -a "app/build/Build/Products/Debug/Better Cartography.app" /tmp/i325.bcarto --args
-AgentProbe coordinator -AgentResourceProfile memory-16gb -AgentProbeExit YES` with the #499
pair installed. The log (`Diagnostics/agent-probe-<stamp>-<pid>.jsonl`, `coordinator.*`
entries) shows, with the real MLX providers: text loaded with its weights reservation;
on the vision acquisition `reservationReleased` → `modelEvicted(text, serializedFor:vision)` →
`modelLoading(vision …)` → `modelLoaded(vision)`; the reverse for the next text
acquisition; a background generation cancelled by forced critical pressure (terminal
`canceled`, `generationCancelled(pressure:critical)`), then `recoveryRequired` with local
choices only, the text model kept because its lease was still held; finally
`modelEvicted(text, removed)` from `unload(reference:)`. This is behaviour on a 64 GB
machine with the 16 GB policy forced, not 16 GB evidence; its durations and footprints are
probe observations, not #509 measurements, and are not recorded as such.

## Native check steps (a person or a GUI-driving agent)

1. `make app`, then `cd engine && cargo run -p carto-cli -- new /tmp/i325.bcarto --crs EPSG:8857`
   and `cargo run -p carto-cli -- add /tmp/i325.bcarto ../testdata/natural-earth/ne_110m_admin_0_countries.geojson`.
2. With the #499 pair installed (`-AgentProbe mlx-text -AgentProbePrepare YES` once if not),
   run `open -W -n -a "app/build/Build/Products/Debug/Better Cartography.app" /tmp/i325.bcarto --args -AgentProbe coordinator -AgentResourceProfile memory-16gb -AgentProbeExit YES`.
   In the newest `~/Library/Application Support/Better Cartography/Diagnostics/agent-probe-*.jsonl`
   confirm, in order: `coordinator.modelLoaded` (text), `coordinator.modelEvicted`
   (`serializedFor:vision`) before `coordinator.modelLoading` (vision), then
   `coordinator.backgroundGeneration` `terminal: canceled`, `coordinator.recoveryRequired`.
3. Repeat with `sudo memory_pressure -l critical` started in another terminal before the
   vision acquisition: expect `coordinator.pressure critical`, the vision acquisition
   refused (`coordinator.acquire.refused`, `pressure:critical`, choices `retry,…`), no cloud
   choice, and no reload after pressure eases.
4. Open a map with terrain, Terrain › Settings…, start a render, pan the canvas while an
   export runs: the render status moves through waiting-for-capacity as before, the canvas
   stays responsive and the export completes (with normal pressure the coordinator admits
   it at once).
5. Close the document: no crash; a new export in another document still runs (the closed
   document's bridge is detached).

## Deferred (not done here, by scope or because it needs hardware/people)

- All of #509, unmet and not measured: 16 GB Apple silicon runs, ten warm runs on an idle
  machine, p95/acknowledgment/cancel latencies, tokens/sec, peak footprint, thermal and
  OOM behaviour; regressions against an accepted profile. No 16 GB Mac was available, as
  `docs/m3-status.md` already records for #41. The built-in byte budgets of both profiles
  are conservative starting values, not measurements; #509 stores measured ones through
  `ResourceProfileStore`.
- The in-app MLX load/unload under real system pressure (step 3 above) and the manual
  canvas-responsiveness check during a terrain render while the text model loads (step 4):
  human steps, not run here.
- Rendering the events (reload notice, recovery choices) is the chat UI's (#45/#507) and
  the runner's (#329); renderer and database budgets are M6 #70's, extending this
  coordinator.

## Contract deviations

- Additive: `ResourceCoordinator.setDowngradeProfiles(_:)` lists the local model profile ids
  a refusal may offer as `.useProfile` (the coordinator never applies them); `ResourceProfile.forProcess(...)`,
  `ResourceProfile.builtIn`, `ResourceProfileStore.init(store:)`, `WorkPriority.outranksOrEquals(_:)`,
  `SystemMemoryPressureSource.physicalFootprint()` and `EngineJobBridge.cancel(jobID:)`.
- `register(_:role:)` is `async` (it may unload the role's previous provider first).
- A lease held at a priority at least as high as the request blocks eviction of its model
  even when no generation runs (#329 releases leases between turns); generations whose lease
  was released keep their priority and are waited for, not cancelled.
- The admission snapshot's `runningExportOrImportCount` is kept by the bridge from the events
  it has seen, and the decider also counts running exports/imports in `live`.
