# #503 Model manager UI: first-run choice, management panel and offline bundle recipe

Branch `issue-503-model-manager-ui-bundle`. The orchestrator folds this file into
`docs/m3-status.md`: the #503 row of "Implementation order", one Evidence-index row, and
the two Human-signoffs rows at the end of this file (both **owed**).

## What shipped

- **Models window** (`app/Sources/Agent/`). One app-level window (identifier
  `ModelManager`), opened by Better Cartography › Models… (`AppDelegate.showModels(_:)`,
  inserted after "Settings…") and, at a launch with no recorded model choice, by
  `applicationDidFinishLaunching`. It never blocks: maps open and work beside it.
  - `ModelManagerModel.swift`: the main-actor `@Observable` state behind the
    `ModelManagerBackend` protocol. Foundation and Observation only, so the hostless
    `BetterCartographyTests` bundle compiles it (added to its sources in
    `app/project.yml`). Rows are `missing`, `staged` (bytes kept from an interrupted or
    cancelled install), `installing` (bytes and the elapsed time measured from the first
    `.downloading` event's `ContinuousClock` instant), `installedUnverified` or
    `verified(VerifiedTimings)`. Every outcome is shown verbatim: install failures are
    `InstallError.errorDescription` (busy, consent, disk, hash, size, transport, bundle).
    The consequence strings are `static let`s and are pinned by tests.
  - `ModelManagerSheet.swift`: the SwiftUI view (a Table with Model, Role, Size,
    Licence, State/progress, Download, Verify, Cold load, Shaders and Warm reply
    columns; a Profile picker; the system-model line; Install…, Cancel Install, Import
    Bundle…, Verify, Measure and Delete…). Also `ModelManagerController`, the only code
    that talks to CartoAgent. Every action goes to the **one** `ModelManagement` that
    `AgentResources.modelManagement()` builds, which unloads through
    `AgentResources.coordinator`. The controller calls `list`,
    `install(entryID:consent: InstallConsent(for: entry))` (the entry the user was
    shown), the handle's `cancel()`, `importBundle(at:consent:)`, `verify` (its
    `VerificationReport.durationMs` and record), `deletionImpact`/`remove` (the
    `DeleteConsent` it was shown, passed back unchanged), `profile`/`setProfile`, and
    `SystemModelProvider().availability()`, mapped one to one. NSAlert confirmations
    show the id, commit prefix, size, source ("Hugging Face at the pinned commit" or the
    bundle path) and the licence notice. Deletion shows `bytesReclaimed`, superseded
    commits and, when `affectsActiveProfile` is set, the delete-while-active consequence.
  - `ModelManagerWindow.swift`: the `NSWindowController` (one per process, held by
    `AppDelegate`). If the shipped catalog cannot be read, it shows a backend that
    reports the problem. Its first-run test skips the debug probe's automated launches
    (`-AgentProbe …`) and `-ModelSetupPrompt NO`.
  - `ModelTimingRunner.swift`: the explicit **Measure** action, never automatic. It runs
    only for a verified model of the active profile whose
    `ModelManagement.providers()` status is `.available` (an `.unverified` snapshot is
    never loaded). It unloads the model, registers an `MLXModelProvider` with the
    coordinator, and times `acquireModel(role:priority: .userRequest)` from
    `.loadingWeights` to `.ready` (cold load). Then it times `warmUp()` (shader
    warm-up; per #522 this is the task's whole duration, which the column help says),
    then reads `result().total` of one `"Reply with OK."` request (warm reply). Then it
    calls `release` and `unload(reference:)`. The result is written with `measuredOn`
    host facts `cpu`, `memoryBytes`, `os` and `app`, built as
    `ProviderProbe.hostDetail()` builds them. No chat UI exists yet (#45), so nothing
    else registers a provider and this displaces no work.
- **CartoAgent Store records** (`app/Packages/CartoAgent/Sources/CartoAgent/Store/`).
  - `MeasuredTimings.swift` adds `MeasuredStageTimings`, stored at
    `<repo-dir>/measured/<commit>.json` and written atomically. The controller deletes
    it after a successful `remove`, for the entry's commit and each superseded commit.
  - `ModelSetupStore.swift` adds `ModelSetupChoice`
    (`{"kind": "system"|"profile"|"none", "profile_id"?, "decided_at", "app_build"}`)
    and `ModelSetupStore` at `LocalModelStore.setupURL` = `<Models>/setup.json`. First
    run means `load() == nil`. An unreadable record asks the question again.
  - Neither file names an installer type (`scripts/check-agent-local-only.sh` passes).
- **Offline bundle recipe.**
  - `scripts/model-catalog/bundle.py` is importable and also a CLI. Its
    `build_model_bundle(catalog, source_store, destination, notices, allowed_spdx=("Apache-2.0",), *, notice_pins=None, check_only=False)`:
    - hashes every catalog file at `<store>/models--<org>--<name>/snapshots/<commit>/<path>`
      (symlinks resolved, and they must stay inside the store) against the catalog's
      size and SHA-256;
    - refuses the whole bundle before copying anything on any mismatch, a missing file,
      a licence outside the allowlist, or a notice that is missing or differs from its
      pin;
    - assembles the bundle in a sibling temporary directory and renames it into place.
      Copies are APFS clones where the volume allows and are hashed again;
    - writes `model-bundle.json` in exactly the `OfflineBundleImporter.Manifest`
      snake_case shape, `models--<org>--<name>/<commit>/<path>`
      (`DirectoryTransport.entryDirectory`), `notices/<entry-id>/LICENSE` and `NOTICE`,
      and `SHA256SUMS` (every copied file plus the manifest);
    - runs on the macOS system Python 3.9 too.
  - `scripts/package-preview.py` gains `--model-bundle` and `--models-source DIR`
    (default: the app's store). It checks the store before packaging, writes
    `dist/<version>/Better-Cartography-<version>-models/` after the app zip, and records
    `models_bundle` (`name`, `entries[id, repo, commit, bytes]`, `manifest_sha256`,
    `notices`) in `release-manifest.json`. Without the flag its behaviour is unchanged.
  - `scripts/collect-preview-licenses.py` lists each model's LICENSE/NOTICE through its
    `save(...)` (component `models/<entry-id>`, ecosystem `model`), checked against the
    pins.
  - `scripts/build-preview.sh` prints the bundle command.
  - `.gitignore` gains `deps/preview/model-bundles/`. No weights are committed.
- **Notices** (`deps/preview/model-notices/<entry-id>/`, pinned in
  `deps/preview/model-notices.json`).
  - `LICENSE` is the upstream Qwen LICENSE file, byte for byte, from
    `https://huggingface.co/Qwen/Qwen3-4B-Instruct-2507/raw/cdbee75f17c01a7cc42f958dc650907174af0554/LICENSE`
    (sha256 `832dd9e0…e92e`; Apache-2.0 with "Copyright 2024 Alibaba Cloud").
  - `Qwen/Qwen3-VL-4B-Instruct@ebb281ec70b05090aa6165b016eac8ec08e71b17` has no LICENSE
    file and declares `license: apache-2.0` in its model card. Its NOTICE says so and
    carries the same licensor's LICENSE file.
  - Each `NOTICE` names the mlx-community conversion repo and commit, the upstream Qwen
    repo and commit, and the source URLs. The upstream commits were read from
    `https://huggingface.co/api/models/<repo>` (`sha`) on 2026-10-14.
- **Manifest binding** (`engine/crates/carto-session/src/capabilities/model.rs`,
  `schemas/capabilities.json` regenerated). `model.catalog.list`'s `bindings.native`
  also cites `AppDelegate.showModels` and `ModelManagerSheet`, because
  `menu_actions_have_rows` requires every menu selector to be cited by a row (the
  `HISTORY_SHEET` pattern of #324). No row, argument, version or availability changed.

## Verification (headless, this branch, M3 Max / macOS 27.0.1 / Xcode 27.0)

| Command | Result |
|---|---|
| `make bindings && make app` | `** BUILD SUCCEEDED **` |
| `make app-test` | BetterCartographyTests 156 tests / 23 suites passed; CartoAgentTests 289 tests / 47 suites passed; `** TEST SUCCEEDED **` |
| `xcodebuild … test -only-testing:CartoAgentTests/BundleRecipeRoundTripTests -only-testing:CartoAgentTests/MeasuredTimingsStoreTests -only-testing:CartoAgentTests/ModelSetupStoreTests -only-testing:BetterCartographyTests/ModelManagerModelTests` | 18 model tests and 7 CartoAgent tests passed (the round trip ran the real `bundle.py` with `/opt/homebrew/bin/python3`, 0.34 s each) |
| `python3 -I -m unittest discover -s scripts/tests` | OK (includes the 15 tests in `test_model_bundle.py`); also OK under `/usr/bin/python3` (3.9.6) for `test_model_bundle.py` |
| `scripts/check-agent-local-only.sh` | `agent local-only guard: ok` |
| `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` | clean; every test result ok (carto-session lib 450 passed, 3 ignored) |
| `cargo run -p carto-session --example capabilities`, `cargo run -p carto-core --example schemas -- --check` | `capabilities.json` regenerated (the binding above); other schemas up to date |
| CLI smoke (`new` EPSG:8857, `add` 110m countries, `render`, `export`) | PNG 1600×1000 inspected (world map in Equal Earth); SVG written |
| `python3 -I scripts/model-catalog/bundle.py --check --output /tmp/bc-503-check` on this Mac's real store | refused, exit 1, nothing written: `README.md is missing` for both entries. Every other file hashed equal to the catalog. The store holds the #41 test-prep snapshots, which have no install record and no model card. Installing (or repairing) each entry from the Models window adds README.md and the records; then the bundle can be built. |

Tests and what they pin:
- `app/Tests/ModelManagerModelTests.swift` (fake backend):
  - install → progress → verified;
  - elapsed time measured from the first download event;
  - cancel keeps the staged bytes, and Install resumes from them;
  - busy, consent and disk errors are shown verbatim;
  - bundle import uses the same install path, and its consent text names the bundle
    path;
  - a corrupt file reads as unverified with the reason;
  - deleting the active model shows the exact cancellation-and-kept text, and the
    profile stays selected but reports the model missing;
  - a stale deletion consent is refused;
  - every timing reads "not measured" until Measure;
  - only a verified model of the active profile can be measured;
  - the licence notice;
  - a profile error is shown verbatim;
  - first run: continue without a model; each of the four system preconditions shows
    its text and records nothing; system available records `.system`; choosing a
    profile installs its missing models and then selects it; a failed install selects
    nothing;
  - an unreadable store leaves the app usable.
- `BundleRecipeRoundTripTests` (CartoAgent):
  - a verified `InstallFixture` store, then the real `bundle.py`, then `importBundle`
    into an empty store: verified, with `source == .offlineBundle(path:)`;
  - the manifest equals `OfflineBundleImporter.manifest(for:catalogPinnedAt:)`;
  - `SHA256SUMS` lists every file;
  - a flipped byte gives `.hashMismatch(model.safetensors)` and nothing goes live;
  - an extra manifest file gives `.bundleMismatch(file: "extra.bin")` before staging.
  - The suite is skipped when no Python is installed.
- `MeasuredTimingsStoreTests` and `ModelSetupStoreTests`: path, round trip, removal,
  damaged files.
- `scripts/tests/test_model_bundle.py`:
  - round-trip layout, manifest shape, notices and `SHA256SUMS`;
  - refusal on a hash, size, missing file, licence outside the allowlist, or changed or
    unpinned notice, each leaving no partial directory;
  - no overwrite; check-only; CLI exit codes;
  - `package-preview.write_model_bundle` and its record, and its refusal;
  - `collect-preview-licenses` lists both model notices;
  - the committed notices cover exactly the shipped catalog and match their pins.

## Contract deviations (also commented on #503)

- `ModelManagerBackend.deletionImpact(entryID:)` and `setProfile(id:)` are
  `async throws`, not `throws`, because the `ModelManagement` actor they reach is
  async. All other signatures are as agreed. `install`/`importBundle` return the stream
  at once. A refusal before the install starts (busy, consent, bundle mismatch) arrives
  as `.failed(message:)` with the installer's wording.
- `ProfileRow.textEntryID` is `String?`: nil when the text role is Apple's system model.
- `ModelManagerSnapshot` gains `profileChosen` (false while the catalog's default
  candidate is shown because no profile was ever chosen).
- `build_model_bundle` gains keyword-only `notice_pins` and `check_only`. The
  positional signature is the agreed one.
- The manifest binding above: a native citation added to `model.catalog.list`,
  required by `menu_actions_have_rows`. Not a new row and not a semantic change.

## Deferred and owed (not claimed here)

- Choosing "Apple's on-device model" at first run records `.system` in `setup.json` and
  checks availability. It cannot make the system model the active profile, because the
  catalog has no system profile and `setProfile` accepts catalog profiles only. Filed
  as [#596](https://github.com/johnymontana/better-cartography/issues/596).
- The five native scenarios with real weights, the network-denied relaunch after an
  offline import, the first-run system-model states (they depend on this Mac's Apple
  Intelligence setting and locale and must be observed), and real cold-load, shader and
  warm-reply timings on named hardware. All are **owed**; steps below.
- Delete while a reply is being generated: no app surface starts a generation before
  #45, so only the delete-of-the-active-profile's-model half is checkable natively now
  (step 6).
- Measured Hugging Face resume runs: #576. Profile recommendation: #509. Chat UI: #45.
  `model.*` manifest rows as host-served tools: #559. DMG and update-channel signing:
  M6 #401.

## Native check steps (owed; an idle Mac, no driving while someone types)

Build: `make app`. App: `app/build/Build/Products/Debug/Better Cartography.app`. The
store is `~/Library/Application Support/Better Cartography/Models`. Each step names what
to record.

0. **First run.**
   1. Move `setup.json` aside if it exists:
      `mv ~/Library/Application\ Support/Better\ Cartography/Models/setup.json /tmp/`.
   2. Launch the app. Expect the Models window above an untitled map, with the box
      "Choose a model for the agent" and "You can use the app without a model; the agent
      features need one."
   3. Record the system-model line it shows. It is one of the five
      `SystemModelStatus` texts and depends on System Settings › Apple Intelligence &
      Siri and the Mac's language and region.
   4. Click "Use Apple's On-Device Model". If unavailable, expect the precondition text
      and that `setup.json` is still absent. If available, `setup.json` holds
      `"kind" : "system"`.
   5. Move `setup.json` aside again, relaunch, click "Continue Without a Model". Expect
      `"kind" : "none"`, the box gone, and the untitled map editable (import a GeoJSON,
      undo it).
1. **Install, progress, timings.**
   1. Better Cartography › Models…. Select `Qwen3-4B-Instruct-2507-4bit` and click
      Install…. The alert names the commit `50d427756c6b`, 2.28 GB, "Hugging Face at the
      pinned commit" and "Licence: Apache-2.0, as stated in README.md". Click Install.
   2. Expect the State column to show bytes, a progress bar, the phase and an elapsed
      time.
   3. When it is Verified, record the Download and Verify columns. The other columns
      read "not measured".
2. **Interrupted download.**
   1. Install `Qwen3-VL-4B-Instruct-4bit`.
   2. At about 30 %, quit the app (⌘Q).
   3. Relaunch and open Models…. Expect "Paused: <bytes> of 3.11 GB kept", where
      `<bytes>` is the offset reached.
   4. Install again. Expect progress to start from the kept offset, not zero. Record
      both byte counts.
   5. Repeat with Cancel Install instead of quitting. Expect "Cancelled. <bytes> already
      downloaded are kept; install again to continue."
3. **Insufficient disk.**
   1. Use a volume or a quota with less than 5.4 GB free, for example a small APFS disk
      image mounted as the store via a symlink.
   2. Install either model. Expect, verbatim:
      "Not enough disk space: free … more (… needed, … available), then try again." and
      that no byte was fetched.
4. **Corrupt file.**
   1. With the text model verified, flip one byte of its live blob:
      `python3 -c "p='<store>/models--mlx-community--Qwen3-4B-Instruct-2507-4bit/blobs/<sha of model.safetensors>'; f=open(p,'r+b'); f.seek(1000); b=f.read(1); f.seek(1000); f.write(bytes([b[0]^1]))"`.
   2. Select the model and click Verify. Expect "1 file does not match the catalog
      (model.safetensors). The install record was withdrawn, so the model is not loaded;
      install it again to repair it." The state should read "Not verified" and Measure
      should be disabled.
   3. Click Install… to repair. Expect it to fetch only the bad file and read Verified.
5. **Measure (timings on named hardware).**
   1. With both models verified, choose the profile "Qwen3 4B text + Qwen3-VL 4B
      vision".
   2. Select the text model and click Measure. Expect, after some seconds, "Measured …:
      cold load …, shader warm-up …, warm reply …". The columns fill in, and hovering
      shows "Measured on Apple M3 Max · 64 GB · Version 27.0.1 … · com.bettercartography.app 0.2.0 (2)".
   3. Record the numbers and `<repo-dir>/measured/<commit>.json` (its `host`).
6. **Delete while active.**
   1. With the pair selected and both models verified, open a map with a few edits
      (undo history) and, in a debug build, Map › Conversation History… with
      `-SeedConversationHistory YES` so there is a conversation.
   2. In Models…, select the text model and click Delete…. The alert must say
      "reclaims 2.28 GB" and "Any reply being generated with this model is cancelled;
      the map, its file, its undo history and the conversation are kept." Confirm.
   3. Expect the row to read "Not installed". The Profile picker keeps the pair and says
      "The selected profile needs qwen3-4b-instruct-2507-4bit…". The map, its undo
      history (Edit › Undo still works) and the conversation are unchanged.
   4. The cancellation of a running reply cannot be driven from the app yet. No chat UI
      starts a generation (#45), and Delete is disabled while Measure runs on that row,
      because Measure's warm-up is not a tracked generation and evicting the weights
      under it is unsafe. The cancellation itself is #42's and #325's tested path:
      `ModelManagement.remove` → `ResourceCoordinator.unload(reference:)` cancels and
      awaits tracked generations. Record it as owed until #45 can start a reply.

7. **Offline import.**
   1. On a store with both models verified, run
      `python3 scripts/package-preview.py --version 0.3.0-m3 --model-bundle --output dist/0.3.0-m3`
      after `scripts/build-preview.sh`. Alternatively run
      `python3 -I scripts/model-catalog/bundle.py --output /tmp/bc-models` (recipe only).
   2. Check `shasum -a 256 -c SHA256SUMS` inside the bundle.
   3. Delete both models in the app.
   4. Select each model, click Import Bundle…, choose the bundle folder, and confirm the
      alert, which shows the bundle path and "Nothing is downloaded". Expect Verified.
      `verified/<commit>.json` should show `"offline_bundle"` with the path.
8. **Network-denied relaunch after the offline import.**
   1. Run
      `python3 scripts/agent-offline/launch.py probe --which all --package /tmp/map.bcarto --execute`
      on an idle Mac.
   2. Expect `AGENT_DONE` with `confinement_verified` and `probe_log_verified` true, the
      log's `network.loopback` `errno: EPERM`, and the selected profile's models loaded
      (`provider.load` ok for mlx-text and mlx-vision).
   3. Record the receipt directory.

## Human signoffs rows (append to docs/m3-status.md)

| Item | State | Evidence |
|---|---|---|
| #503 native scenarios (interrupted download, insufficient disk, corrupt file, delete-while-active, offline import) | owed | steps 0–7 of `docs/m3/503-model-manager-ui.md`, real weights on this Mac |
| #503 network-denied relaunch after offline import (`scripts/agent-offline/launch.py probe --which all --execute`) | owed | step 8 of `docs/m3/503-model-manager-ui.md` |
