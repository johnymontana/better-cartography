# #42 Local model store: verified installation, catalog and profiles

**2026-10-14 qualification update:** the real Hugging Face cancellation and
process-restart checks now pass with exact byte ranges and catalog SHA-256.
[The #576 measurements](576-measured-hub-resume.md) supersede the historical
per-file-only resume result and pending-permission qualification below.

Branch `issue-42-model-store-catalog-install`. This file holds the evidence the
orchestrator folds into `docs/m3-status.md`: a `### #42 install evidence` section under
"Model profiles", one Limitations bullet and one row in the Evidence index.

## What shipped

- **Catalog** (`app/Packages/CartoAgent/Sources/CartoAgent/Catalog/`). `ModelCatalog` is
  loaded from `Catalog/Resources/model-catalog.json`, a resource inside the signed app
  bundle (`Contents/Resources/CartoAgent_CartoAgent.bundle`). It holds exactly #499's
  shipped pair, each pinned by repo, commit and per-file SHA-256 and size:
  `mlx-community/Qwen3-4B-Instruct-2507-4bit@50d427756c6b1b2fe0c0a10f67fbda1fc8e82c1b`
  (11 files, 2 277 298 813 B) and
  `mlx-community/Qwen3-VL-4B-Instruct-4bit@2fd8dacbdb8f1e54b8c005f081ec5bf79c56376b`
  (14 files, 3 108 058 648 B). The pinned files are the weights, the JSON configs and
  tokenizer, the chat template, and `README.md`, the model card that declares Apache-2.0.
  Neither repo has a LICENSE file. One candidate profile, `qwen3-4b-pair`, has
  `recommended: false`. `Qwen3-4B-4bit` and `Qwen3-8B-4bit` are left out because #509
  has not recorded them. `validate()` rejects a bad commit, hash, size, total, licence or
  profile reference.
- **Pins** (`scripts/model-catalog/pin.py`). The script reads
  `https://huggingface.co/api/models/<repo>/tree/<commit>?recursive=1`, run once on
  2026-10-13. For an LFS file it takes `lfs.oid` and checks it against the local blob it
  hashes. For any other file it checks the git blob id against the tree, using the
  local copy or `raw/<commit>/<path>`, then computes the SHA-256. All 4 LFS blobs and 19
  of the 21 non-LFS files were checked against the local snapshot. The 2 README.md
  files came from `raw` at the commit. The receipts are in
  `docs/qa/model-catalog/<org>--<name>@<commit>.json`. `pin.py --check` and
  `scripts/tests/test_model_catalog.py` rebuild the catalog from the receipts offline.
- **Store additions** (`Catalog/InstallRecord.swift`). Each commit gets
  `models--<org>--<name>/verified/<commit>.json` (an `InstallRecord` with the verified
  files, the source and the stage timings). Partial files live under
  `staging/<repo-dir>/<commit>/<path>.partial`. `profile.json` sits at the root.
  `installState(for:)` reports one of `missing`, `installing(bytes)`,
  `installedUnverified` or `verified`. `installedSnapshot` behaves as before.
- **Installer** (`Install/ModelInstaller.swift`). The installer works in this order:
  1. It refuses to start unless the consent matches the entry's id, commit and size.
  2. It checks free space for the bytes still to fetch plus a 5 % margin before any
     fetch starts.
  3. It clones files the store already holds at the right hash into staging, so a
     repair or update fetches only what is missing or wrong.
  4. It fetches the rest into staging.
  5. It checks the size and streams a SHA-256 over every file. A mismatch deletes
     that partial file and the transport's cached copy of it (`ModelTransport.discard`),
     so a retry fetches fresh bytes.
  6. It renames the blobs into place, then moves the snapshot live with one `rename`
     (`RENAME_SWAP` when that commit's directory already exists).
  7. It writes the record, then `refs/main`, then drops blobs that no snapshot links to.

  An older verified commit is never touched and stays installed.
- **Transports**:
  - `HubTransport` downloads from Hugging Face at the pinned commit only, through
    `HubClient.downloadFile`. The client is built with the fixed host
    `https://huggingface.co` and no bearer token, so `HF_ENDPOINT`, `HF_TOKEN` and the
    saved token file are ignored. Its `HubCache` lives inside the entry's staging
    directory. **Resume over Hugging Face is per file, not per byte**, measured in
    "Interrupted Hugging Face download" below. A file that finished downloading stays
    in that cache and is not fetched again after an interruption. A file interrupted
    mid-transfer starts again from byte zero: swift-huggingface 0.9's URLSession path
    (the Xet trait is off) keeps the partial bytes only in URLSession's own temporary
    `CFNetworkDownload_*.tmp`, which a cancel discards, and fills its `.incomplete`
    blob only when a Range response arrives, so no Range request is ever sent after a
    cancel or a relaunch. `fetch` also deletes `partial` before each call, so the
    installer counts zero staged bytes for a Hub file (its free-space check and
    progress start from zero on a retry). #42's Task 2 ("explicit resumable download")
    is therefore met for the installer's own staging (`FakeTransport`,
    `DirectoryTransport`: byte-level) and only at file granularity for Hugging Face.
    Byte-level resume of a Hugging Face file needs a transport that keeps the partial
    bytes (resume data or its own Range request); that is not in this PR. On a size or hash
    mismatch, `discard` removes the cache's snapshot link and blob for that file; without
    this, `downloadFile`'s cached fast path would replay the same bad bytes on every
    retry.
  - `DirectoryTransport` reads from offline bundles.
  - `Testing/FakeTransport` is for tests.
- **Offline bundles** (`OfflineBundleImporter`). A bundle is `model-bundle.json` plus
  `models--<org>--<name>/<commit>/<files>`. The manifest must list exactly the
  catalog's files, or the import is refused before any copy. The installer then hashes
  every copied file again.
- **Facade** (`Install/ModelManagement.swift`). `list`, `install`, `cancel`,
  `importBundle`, `verify` (re-hashes, writes or withdraws the record, never deletes
  files), `deletionImpact`/`remove` (unloads the active model first and leaves
  `profile.json` as it was), `profile`, `setProfile(id:)` (every MLX reference must be
  verified at its pinned commit) and `providers`. One install, import or removal per
  entry runs at a time. Hub installs and bundle imports share the installer's
  `running` table (`ModelInstaller.install(_:consent:transport:)`). `remove` reserves
  the entry before it awaits `unload`, so an install or import that reaches the actor
  during that await is refused with `.busy`.

  Round 2 changes:
  - `verify` holds the entry too: an install, import, removal or second verification
    of it fails with `.busy` while it runs. The hashing runs on a detached task, so
    `list`, `cancel` and the other entry's operations still answer during the 4.3 s
    the vision model takes.
  - `remove` and `deletionImpact` also cover superseded snapshots. These are snapshots
    of the entry's repository at commits no catalog entry pins, left behind when an
    update re-pinned the entry. `DeleteConsent.supersededCommits` lists them, and their
    unique blobs are counted in `bytesReclaimed`.
  - A record that `verify` writes for a snapshot that had none uses the new
    `InstallRecord.Source.unknown`; it no longer claims `.huggingFace`.
  - `providers()` (`model.provider.list`) reports
    `.unavailable(.unverified(repo:))` for a catalog-pinned model whose files are
    present but which has no record. That covers a model never verified and one whose
    record `verify` withdrew because of corrupt bytes. `MLXModelProvider` itself still
    loads any complete snapshot. Callers that build a provider to run it (#502, #503)
    must check `providers()` first.
- **Error wording.** `InstallError` is a `LocalizedError`. Its `errorDescription` says
  what went wrong and what to do, for example "Not enough disk space: free 1.2 GB
  more …" or "model.safetensors is corrupt … install again". #503 and the #502 tool
  results should show this text rather than write their own.
- **Consent and source.** `InstallConsent` binds the entry, commit and size. It has no
  source field, because the call fixes the source: `install` only downloads from
  Hugging Face at the pinned commit (fixed host), and `importBundle` copies from the
  bundle directory the user picks in the same step that grants consent. Every file is
  checked against the catalog's SHA-256 whichever source it came from.
- **Probe**. `-AgentProbePrepare YES` now installs through `ModelFetch` →
  `ModelManagement.install` with `InstallConsent.probe`. It logs `install.download`,
  `install.verify`, `install.installed` and an `install.state` line per model.
  `-AgentProbeModels <dir>` selects a different store root. MLX providers load the
  catalog's pinned commit. `HubDownloader.swift` is deleted.
- **Manifest** (`capabilities/model.rs`; only the `model.*` block changed). Host-only
  rows, owned by #42: `model.weights.add`, `model.weights.cancel` (new),
  `model.weights.remove` and `model.weights.import` (new). Rows pending on **#502**
  (owner #502, summary "Swift-hosted; #502 routes Model-domain tools to
  CartoAgent.ModelManagement"): `model.catalog.list`, `model.weights.verify`,
  `model.profile.get`, `model.profile.set` (version 2, one `profile_id` argument) and
  `model.provider.list`. Every row cites the `ModelManagement` members as
  `bindings.native`. Installs are Swift-side jobs (InstallHandle events), not #497
  engine jobs.
- **Guard** (`scripts/check-agent-local-only.sh`). `Catalog/` is now scanned. Only
  `Install/ModelFetch.swift` must be `#if DEBUG`. Naming `ModelInstaller`,
  `ModelManagement`, `OfflineBundleImporter` or `HubTransport` in Providers/,
  Conversation/, Store/, Catalog/ or Testing/ is an error. Install/ may download, but it
  gets a second scan for the cloud-model spellings (`PrivateCloudCompute`,
  `privateCloudCompute`, `Anthropic`/`anthropic`). ADR 0004 is amended to match.

## Verification (this Mac: Apple M3 Max, 64 GB, macOS 27.0.1, Xcode 27.0)

| Command | Result |
|---|---|
| `scripts/check-agent-local-only.sh` | `agent local-only guard: ok` |
| `python3 -m unittest discover -s scripts/tests` | 62 tests OK (5 new catalog tests, 4 new guard tests) |
| `scripts/model-catalog/pin.py --check` | `model catalog: matches receipts` |
| `make bindings && make app` | `BUILD SUCCEEDED`; the catalog resource is in the app bundle |
| `xcodebuild … test` (`make app-test`) | `TEST SUCCEEDED`. App suite: 124 tests; CartoAgent suite: 68 tests (21 new: ModelInstallerTests 9, ModelManagementTests 8 including offline bundles, ProfileStoreTests 2, ModelCatalogTests 5) |
| Review fixes, round 1: `make app-test` | `TEST SUCCEEDED`. App suite 124 tests; CartoAgent suite 72 tests. The 4 new tests: a removal whose `unload` starts a Hub install and a bundle import of the same entry (both refused with `.busy`); a Hub install and an import of one entry never running together; a corrupt cached file discarded so the retry succeeds; the error wording |
| Review fixes, round 1: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` | clean, clean, 1 374 passed / 0 failed (no engine change in this round) |
| Review fixes, round 1: `python3 -m unittest scripts/tests/test_agent_local_only.py`, `scripts/check-agent-local-only.sh` | 21 tests OK (new: cloud-model spellings planted in Install/ fail); `agent local-only guard: ok` |
| Review fixes, round 2: `make bindings && make app`, `make app-test` | `BUILD SUCCEEDED`; `TEST SUCCEEDED`. App suite 124 tests; CartoAgent suite 76 tests. The 4 new tests: repair of a corrupt installed blob (same size, wrong hash) fetches only that file, swaps a new snapshot directory live and rewrites the record; `providers()` reports a corrupt active model `unverified`; a held verification refuses install, import, removal and a second verify of the entry with `.busy` while `list()` and the other entry's verify answer; removing an updated entry also removes the superseded commit and reclaims its bytes. An existing test now checks that a re-created record's source is `.unknown`. All mocked (FakeTransport) |
| Review fixes, round 2: `scripts/check-agent-local-only.sh`, `python3 -m unittest discover -s scripts/tests`, `pin.py --check`, `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` | ok; 63 tests OK; matches receipts; clean; clean; 1 374 passed, 0 failed (no engine change in this round) |
| `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo test -p carto-session -p carto-ffi -p carto-cli -- capabilit` | ok |
| `cargo run -p carto-session --example capabilities -- --check` | 185 operations: implemented 0, pending-adapter 156, host-only 22, unavailable 7 |
| `CARTO_REQUIRE_GPU=1 cargo test --workspace` | 1 373 passed, 0 failed. `carto-data/tests/terrain_masks.rs::cancel_interrupts_a_native_filter_without_committing_a_partial_snapshot` hung for more than 10 min and was skipped; this is the known #529 hang, and no `carto-data` code changed here |
| CLI smoke (new/add/render/export) | ok; the PNG was inspected |

The mocked installer tests are infrastructure tests: interruption and resume, corrupt
bytes, insufficient disk (injected `availableBytes`), cancel, update with a
known-good commit kept, consent mismatch, a repair that fetches nothing, a good and a
tampered offline bundle, and a refused bundle manifest. They are not model qualification.

### #42 install evidence (real network and real models, this Mac)

**Which build this evidence is for.** The three runs below were made between 03:37Z
and 03:54Z on 2026-10-14 (21:37–21:54 local). The build predates review round 1: the
newest commit on the branch at the time was `b2f4d4c` (21:13 local). Commit `770062b` then changed `HubTransport`: the client is now
`HubClient(host: "https://huggingface.co", bearerToken: nil, cache:)` instead of
`HubClient(cache:)`, which read `HF_ENDPOINT` and the saved token from the environment.
The same commit added `discard()` and the installer's busy table and per-file discard.
The full install path (`ModelInstaller` driving the round-1 `HubTransport`) has
therefore not downloaded from Hugging Face. The round-1 `HubTransport.fetch` itself has
downloaded one file, the 2.26 GB text weights, in the interrupted-download check below
(build `b5239ef` plus that check's test). The runs
below show that the pinned files, hashes and sizes are right and that the
store/verify/load path works on real models. They are not evidence for the round-1
client construction. A re-run at head (step 2 of the native check, with a fresh
`-AgentProbeModels` store, about 5.4 GB) is still owed. It was not run in round 2,
because a multi-gigabyte download needs the owner's go-ahead in this session.

Logs: `docs/qa/agent-providers/10-42-install-prepare-all.jsonl`,
`11-42-network-denied-verified.jsonl` and `12-42-network-denied-store-empty.jsonl`. Each
run used `-AgentProbeModels` with a fresh store root, so the user's default store was not
touched.

| Stage | Qwen3-4B-Instruct-2507-4bit | Qwen3-VL-4B-Instruct-4bit |
|---|---|---|
| Download (`install.download`) | 268.1 s for 2 277 298 813 B (≈8.5 MB/s) | 531.3 s for 3 108 058 648 B (≈5.9 MB/s) |
| Verification (`install.verify`, SHA-256 of every file) | 1.7 s | 4.3 s |
| Install total (`install.installed`) | 269.8 s | 535.7 s |
| First cold load (`provider.load`) | 5.58 s | 5.60 s |
| Shader compilation (`provider.warmUp`) | 20.16 s | 5.40 s |
| Warm text response (`generation.text`) | 0.93 s (first visible 0.37 s) | 2.41 s (first visible 0.60 s) |
| Relaunch with network denied: load / warm-up / text | 1.82 s / 0.08 s / 0.23 s | 1.20 s / 0.11 s / 0.52 s |

Download time depends on the network; what was measured is throughput. A fixed
first-launch deadline cannot be derived from it. After installing, the probe selected
`qwen3-4b-pair`. The relaunch under
`sandbox-exec -p '(version 1)(allow default)(deny network*)'` recorded
`network.loopback` EPERM / `networkDenied: true` and `install.state` `verified` for both
models with profile `qwen3-4b-pair`. Both models loaded and answered. The empty store
under the same denial reported `install.state` `missing` and `assetsMissing` for both
MLX models, and nothing was fetched: absent assets need an explicit install. Run 1
took 949 s in total, the denied relaunch 35 s.

### Interrupted Hugging Face download (review round 3)

`Tests/CartoAgentTests/HubResumeTests.swift` is an opt-in test (skipped unless
`CARTO_HUB_RESUME` is set). It calls the shipping `HubTransport.fetch` for one catalog
file against `huggingface.co`, cancels it once the reported bytes pass a cut, lists what
is left on disk, fetches the file again and checks its size and SHA-256 against the
catalog. It used a temporary store under the session scratch directory, never the
user's store. Run on 2026-10-14 (UTC) at `b5239ef` plus the test:

```sh
TEST_RUNNER_CARTO_HUB_RESUME=qwen3-4b-instruct-2507-4bit/model.safetensors \
TEST_RUNNER_CARTO_HUB_RESUME_CUT=0.2 TEST_RUNNER_CARTO_HUB_RESUME_DIR=<empty dir> \
xcodebuild … test -only-testing:CartoAgentTests/HubResumeTests
```

| Step | Result |
|---|---|
| File | `model.safetensors` of `mlx-community/Qwen3-4B-Instruct-2507-4bit@50d4277…`, 2 263 022 417 B |
| First fetch | cancelled after 9.54 s at 469 333 381 B reported (20.7 %); `NSURLErrorDomain -999 cancelled`. The bytes came from the Xet bridge CDN (`us.aws.cdn.hf.co/xet-bridge-us/…`) through the plain HTTPS path, not the Xet client |
| On disk after the cancel | the `.hub` cache held only the blob's 0-byte `.lock`: **no `.incomplete` blob**. The 469 333 381 B sat in URLSession's `CFNetworkDownload_*.tmp` in the runner's temporary directory, which was gone after the run |
| Second fetch | 30.24 s for the whole file. Its first progress report was 64 619 B, so it started from byte zero rather than from 469 333 381 B. 2 263 022 417 B in 30.2 s is about 75 MB/s, consistent with a full transfer (the first fetch ran at about 49 MB/s) |
| Result | 2 263 022 417 B, SHA-256 `2a73c6c2…eb44173f`: **matches the catalog** |
| Re-run with the cache from the first run | the first fetch returned from the cache in 0.32 s with all 2 263 022 417 B and the second in 0.26 s: a file that completed is not fetched again. SHA-256 matches |

So an interrupted Hugging Face install loses at most the file in flight: completed
files are kept in the `.hub` cache and reused, and the interrupted file restarts from
zero. Its final bytes are verified against the catalog either way. Byte-level resume is
measured only for the installer's own staging (`FakeTransport`, `DirectoryTransport`).
A process kill was not run; it can only leave less behind than a cancel, since the
partial bytes are never in the store.

## Deferred (and why)

- First-run choice, the management UI, the native delete-while-active check, a genuine
  low-disk run and the DMG/offline-bundle recipe belong to #503.
- Profile recommendation, the 16 GB hardware run and RAM estimates belong to
  #509/#325/#48. `recommended` stays false and `ram_estimate_bytes` is null.
- Agent tool exposure of the five pending rows belongs to #502.
- Byte-level resume of a Hugging Face file. The interrupted-download check below shows
  that an interrupted Hub file restarts from byte zero (completed files are kept). A
  transport that keeps the partial bytes is a follow-up; Task 2 is qualified
  accordingly in the issue.
- A real-network install at the branch head, which would exercise the round-1
  `HubTransport` (fixed host, no token, `discard`), has not been run (see "Which build
  this evidence is for"). Step 2 of the native check does it.
- Gating `MLXModelProvider.load` on the install record is left to the callers that
  build providers to run (#502, #503), through `providers()`. The provider itself
  stays record-agnostic, so the #41 preparation and tests keep loading.
- Measured capabilities in the catalog are not recorded until #509 measures them.
- #42's Task 3 (UI) and Task 6 (offline recipe/DMG) are #503's, per the 2026-10-13
  amendment.

## Contract deviations from the round's #42 contract

- `InstallError` has one more case, `io(String)`, for local file failures.
- Round 2 additions:
  - `DeleteConsent.supersededCommits: [String]` (an init parameter that defaults to
    `[]`).
  - `InstallRecord.Source.unknown`.
  - `ProviderAvailability.UnavailableReason.unverified(repo:)`.
  - `.busy` now also covers a running `verify`.
- `ModelTransport` requires `var source: InstallRecord.Source`, because the record
  must say where its bytes came from.
- `VerificationReport.files` holds `FileResult` structs instead of tuples, so the
  report can be `Equatable`.
- `CatalogStatus`, `VerificationReport` and `ProviderStatus` are nested in
  `ModelManagement`.
- These are added: `ModelManagement.deletionImpact(entryID:)`, `ModelManagement.live`,
  `ModelInstaller.progress(entryID:)`, `ModelProfile.references`, and
  `LocalModelStore.writeInstallRecord`, `.removeInstallRecord`, `.stagedBytes`,
  `.snapshotDirectory` and `.stagingDirectory(repo:commit:)`.
- `InstallError` also has `busy(entryID:)`. A second install, import or removal of an
  entry that is already being installed or removed fails at once with it: as a thrown
  error from `ModelManagement`, or as the stream's `.failed` from `ModelInstaller`.
- `ModelInstaller.install` takes an optional `transport:`. Bundle imports pass
  `DirectoryTransport` there instead of building a second installer.
- `ModelTransport` has a `discard(_:of:)` requirement. A default no-op covers
  transports with no cache of their own.
- `licence.files` is `["README.md"]` because neither repo ships a LICENSE.
- The `model.weights.import` arguments are `path` and `repo`.
- In `capabilities/tests.rs`, besides the second root in `app_surface()` and one fixture
  assertion, `"actor "` was added to the Swift type keywords (`ModelManagement` is an
  actor) and `#502` to `ADAPTER_OWNERS`.

## Native check (person or GUI agent)

There is no UI yet (#503). The check is the probe:

1. Run `make app`.
2. Make an empty store directory and run
   `"app/build/Build/Products/Debug/Better Cartography.app/Contents/MacOS/Better Cartography" -AgentProbe all -AgentProbePrepare YES -AgentProbeExit YES -AgentProbeModels /tmp/m42 <any .bcarto>`.
   This downloads about 5.4 GB.
3. In the newest `~/Library/Application Support/Better Cartography/Diagnostics/agent-probe-*.jsonl`,
   expect `install.download`, `install.verify` and `install.installed` for both models,
   and `install.state` `verified` with profile `qwen3-4b-pair`.
4. Relaunch without `-AgentProbePrepare` under
   `sandbox-exec -p '(version 1)(allow default)(deny network*)'`. Expect `network.loopback`
   `networkDenied: true`, both MLX models `provider.load` ok, and `generation.text` ok.
5. Delete `/tmp/m42`.
6. Optional interruption check: start step 2 against a fresh `/tmp/m42r` and quit the
   app during the 3 GB vision download. Run it again. Expect `install.installed` and
   `install.state` `verified`, the text model not downloaded again, and the vision
   weights downloaded again from zero (see "Interrupted Hugging Face download"). Delete
   `/tmp/m42r`. The transport-level version of this check is `HubResumeTests`, below.

### Interrupted Hugging Face download: byte-level resume (2026-10-14, #541)

`HubTransport` no longer goes through swift-huggingface's `downloadFile`. It sends its own
`Range: bytes=<size of the staged .partial>-` request and appends to the partial as bytes
arrive. A file interrupted mid-transfer, by a cancel or a process kill, now resumes from the
interrupted offset instead of byte zero, and the `.hub` cache is gone. The round-3 table
above records the old behaviour. The deterministic tests, the two-phase `HubResumeTests`
commands and the pending measured run are in [541-hub-resume.md](541-hub-resume.md).
